use std::{collections::HashSet, rc::Rc};

use desktop_shell::controls::custom_color::CustomColor;
use gpui_component::{input::InputEvent, popover::Popover};
use ui::{
    InputState,
    color::{STANDARD_COLORS, palette_heading, parse_hex, theme_lightness, theme_name},
};

use super::*;

const PALETTE_WIDTH: Pixels = px(260.);
const CHIP: Pixels = px(21.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Toolbar(Tool),
    Sidebar(Tool),
    Overflow,
}

#[derive(Clone)]
struct OpenPalette {
    anchor: Anchor,
    tool: Tool,
    target: StyleTarget,
    focus: FocusHandle,
    custom: Option<Entity<InputState>>,
    interaction: ColorInteraction,
}

#[derive(Clone, Copy)]
enum ColorInteraction {
    Choose,
    Drag,
}

#[derive(Default)]
enum ColorHold {
    #[default]
    Idle,
    Waiting { _task: Task<()> },
}

#[derive(Default)]
pub(in crate::render) struct ColorPickerState {
    active: Option<OpenPalette>,
    hold: ColorHold,
    contrast: bool,
}

impl ColorPickerState {
    pub(in crate::render) fn focused_input(&self, w: &Window, cx: &App) -> bool {
        self.active
            .as_ref()
            .and_then(|panel| panel.custom.as_ref())
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(w))
    }
}

#[derive(Clone)]
pub(super) struct PaletteSnapshot {
    panel: OpenPalette,
    selected: Option<u32>,
    contrast: bool,
    fills: Rc<HashSet<u32>>,
    theme: [u32; 12],
}

impl PaletteSnapshot {
    pub(super) fn read(view: &OfficeView) -> Option<Self> {
        let panel = view.sheets.color_picker.active.as_ref()?;
        if !panel.target.matches(view) {
            return None;
        }
        let book = view.workbook_session()?;
        let Target::Cell(sheet, row, column) = panel.target.cell? else {
            return None;
        };
        let style = book.resolved_cell_style(sheet, row, column);
        let font = panel.tool == FontColor;
        let contrast = font && view.sheets.color_picker.contrast;
        Some(Self {
            panel: panel.clone(),
            selected: style.and_then(|style| if font { style.font.color } else { style.fill }),
            contrast,
            fills: Rc::new(if contrast {
                fill_colors(view, &panel.target)
            } else {
                HashSet::new()
            }),
            theme: *book.theme_colors(),
        })
    }
}

impl SheetFormatting {
    pub(super) fn toolbar_color(
        &self,
        tool: Tool,
        id: &'static str,
        label: &'static str,
        choice: FormatChoice,
        style: impl FnOnce(Button) -> Button,
    ) -> AnyElement {
        if !self.enabled {
            return style(Button::new(id, label).tip(label).enabled(false)).into_any_element();
        }
        let anchor = Anchor::Toolbar(tool);
        let target = self.target.clone();
        let hold = target.clone();
        let right_click = target.clone();
        let release = target.editor.clone();
        let cancel = release.clone();
        let button = style(action_button(id, label, move |_, w, cx| {
            let _ = target.editor.update(cx, |view, cx| {
                if target.matches(view)
                    && view.sheets.color_picker.active.is_none()
                    && view.can_format_sheet(w, cx)
                {
                    let allowed = match choice {
                        FormatChoice::FontColor(Some(color))
                            if view.sheets.color_picker.contrast =>
                        {
                            supports_color(color, &fill_colors(view, &target))
                        }
                        _ => true,
                    };
                    if allowed {
                        view.apply_format_choice(choice, w, cx);
                    } else {
                        view.open_sheet_colors(anchor, tool, target.clone(), ColorInteraction::Choose, w, cx);
                    }
                }
            });
        }))
        .tip(format!(
            "Apply {} · Hold or right-click for options",
            label.to_lowercase()
        ))
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            let window = w.window_handle();
            let _ = hold.editor.update(cx, |view, cx| {
                let target = hold.clone();
                let task = flyout::after_hold(cx, move |_, cx| {
                    cx.defer(move |cx| {
                        let _ = cx.update_window(window, |_, w, cx| {
                            let _ = target.editor.update(cx, |view, cx| {
                                view.open_sheet_colors(anchor, tool, target.clone(), ColorInteraction::Drag, w, cx);
                            });
                        });
                    });
                });
                view.sheets.color_picker.hold = ColorHold::Waiting { _task: task };
            });
        })
        .on_mouse_down(MouseButton::Right, move |_, w, cx| {
            cx.stop_propagation();
            let _ = right_click.editor.update(cx, |view, cx| {
                view.open_sheet_colors(anchor, tool, right_click.clone(), ColorInteraction::Choose, w, cx);
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            let _ = release.update(cx, |view, _| {
                view.sheets.color_picker.hold = ColorHold::Idle;
                if let Some(picker) = &mut view.sheets.color_picker.active {
                    picker.interaction = ColorInteraction::Choose;
                }
            });
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            let _ = cancel.update(cx, |view, _| view.sheets.color_picker.hold = ColorHold::Idle);
        });
        let choose = format!("Choose {label}");
        let corner = flyout::corner_button(
            Button::new(SharedString::from(format!("{id}-corner")), choose.clone()),
            choose,
        );
        div()
            .relative()
            .flex_none()
            .child(button)
            .child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .occlude()
                    .child(self.color_popup(anchor, Some(tool), corner)),
            )
            .into_any_element()
    }

    pub(super) fn sidebar_color(&self, tool: Tool, trigger: Button) -> AnyElement {
        if !self.enabled {
            return trigger.into_any_element();
        }
        self.color_popup(Anchor::Sidebar(tool), Some(tool), trigger)
            .into_any_element()
    }

    pub(super) fn sidebar_color_button(
        &self,
        tool: Tool,
        id: SharedString,
        label: &'static str,
    ) -> Button {
        let target = self.target.clone();
        action_button(id, label, move |_, w, cx| {
            let _ = target.editor.update(cx, |view, cx| {
                view.open_sheet_colors(Anchor::Sidebar(tool), tool, target.clone(), ColorInteraction::Choose, w, cx);
            });
        })
    }

    pub(super) fn overflow_color(&self, tool: Tool) -> PopupMenuItem {
        let (id, label, symbol) = tool.presentation();
        let target = self.target.clone();
        PopupMenuItem::element(move |_, _| {
            div()
                .debug_selector(move || format!("{id}-overflow"))
                .child(label)
        })
        .accessibility_label(label)
        .icon(icon(symbol, 16.))
        .disabled(!self.enabled)
        .on_click(move |_, w, cx| {
            let _ = target.editor.update(cx, |view, cx| {
                view.open_sheet_colors(Anchor::Overflow, tool, target.clone(), ColorInteraction::Choose, w, cx);
            });
        })
    }

    pub(in crate::render) fn color_overflow_popup(&self) -> Option<Div> {
        let active = self.palette.as_ref()?;
        (active.panel.anchor == Anchor::Overflow).then(|| {
            div().absolute().top_0().left_0().child(
                self.color_popup(
                    Anchor::Overflow,
                    None,
                    Button::new("sheets-color-overflow-anchor", "Color palette")
                        .size(px(32.))
                        .enabled(false)
                        .opacity(0.),
                ),
            )
        })
    }

    fn color_popup(&self, anchor: Anchor, tool: Option<Tool>, trigger: Button) -> ColorPopup {
        ColorPopup {
            anchor,
            tool,
            target: self.target.clone(),
            trigger,
            c: self.c,
            palette: self
                .palette
                .as_ref()
                .filter(|palette| palette.panel.anchor == anchor)
                .cloned(),
        }
    }
}

#[derive(IntoElement)]
struct ColorPopup {
    anchor: Anchor,
    tool: Option<Tool>,
    target: StyleTarget,
    trigger: Button,
    c: Colors,
    palette: Option<PaletteSnapshot>,
}

impl RenderOnce for ColorPopup {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            anchor,
            tool,
            target,
            trigger,
            c,
            palette,
        } = self;
        let id = match anchor {
            Anchor::Toolbar(tool) | Anchor::Sidebar(tool) => tool.presentation().0,
            Anchor::Overflow => "sheets-color-overflow",
        };
        let sidebar = matches!(anchor, Anchor::Sidebar(_));
        Popover::new((id, usize::from(sidebar)))
            .p(px(12.))
            .rounded(px(14.))
            .mouse_button(if sidebar {
                MouseButton::Right
            } else {
                MouseButton::Left
            })
            .open(palette.is_some())
            .trigger(trigger.expanded(palette.is_some()))
            .on_open_change(move |open, w, cx| {
                let _ = target.editor.update(cx, |editor, cx| {
                    if *open {
                        if let Some(tool) = tool {
                            editor.open_sheet_colors(anchor, tool, target.clone(), ColorInteraction::Choose, w, cx);
                        }
                    } else if editor
                        .sheets
                        .color_picker
                        .active
                        .as_ref()
                        .is_some_and(|panel| panel.anchor == anchor)
                    {
                        editor.sheets.color_picker.active = None;
                        cx.notify();
                    }
                });
            })
            .when(sidebar, |popover| {
                popover.trigger_style(div().w_full().style().clone())
            })
            .when_some(palette, |popover, palette| {
                let focus = palette.panel.focus.clone();
                let height = (w.viewport_size().height - px(44.)).max(px(65.));
                popover.track_focus(&focus).child(
                    div()
                        .id("sheets-color-pages")
                        .track_focus(&focus)
                        .max_h(height)
                        .overflow_y_scroll()
                        .child(palette_body(palette, c, cx)),
                )
            })
    }
}

impl OfficeView {
    fn open_sheet_colors(
        &mut self,
        anchor: Anchor,
        tool: Tool,
        target: StyleTarget,
        interaction: ColorInteraction,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if !target.matches(self) || !self.can_format_sheet(w, cx) {
            return;
        }
        self.sheets.color_picker.hold = ColorHold::Idle;
        self.sheets.color_picker.active = Some(OpenPalette {
            anchor,
            tool,
            target,
            focus: cx.focus_handle(),
            custom: None,
            interaction,
        });
        cx.notify();
    }

    fn choose_sheet_color(&mut self, value: Option<u32>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.sheets.color_picker.active.as_ref() else {
            return;
        };
        if !panel.target.matches(self) || !self.can_format_sheet(w, cx) {
            return;
        }
        let choice = if panel.tool == FontColor {
            if self.sheets.color_picker.contrast
                && value
                    .is_some_and(|color| !supports_color(color, &fill_colors(self, &panel.target)))
            {
                return;
            }
            FormatChoice::FontColor(value)
        } else {
            FormatChoice::Fill(value)
        };
        self.sheets.color_picker.active = None;
        self.apply_format_choice(choice, w, cx);
    }

    fn custom_sheet_color(&mut self, base: u32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.sheets.color_picker.active.as_mut() else {
            return;
        };
        let input = cx.new(|cx| InputState::new(w, cx).default_value(format!("#{base:06X}")));
        panel.custom = Some(input.clone());
        cx.subscribe_in(&input, w, |view, field, event, w, cx| {
            if view
                .sheets
                .color_picker
                .active
                .as_ref()
                .and_then(|panel| panel.custom.as_ref())
                != Some(&field)
            {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(color) = parse_hex(&field.read(cx).value())
            {
                view.choose_sheet_color(Some(color), w, cx);
            }
            cx.notify();
        })
        .detach();
        w.defer(cx, move |w, cx| {
            input.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
        });
        cx.notify();
    }
}

fn palette_body(palette: PaletteSnapshot, c: Colors, cx: &App) -> Div {
    let PaletteSnapshot {
        panel,
        mut selected,
        contrast,
        fills,
        theme,
    } = palette;
    let body = col()
        .w(PALETTE_WIDTH)
        .gap(px(6.))
        .text_color(c.fg)
        .text_size(px(13.))
        .debug_selector(|| "sheets-color-palette".into());
    let font = panel.tool == FontColor;
    if let Some(input) = panel.custom.as_ref() {
        return custom_body(body, &panel, input, selected, &fills, cx);
    }
    let base = selected.unwrap_or(if font { 0x000000 } else { 0xffffff });
    let clear_label = if font { "Automatic" } else { "No fill" };
    let clear = choose_button(&panel, "sheets-color-clear", clear_label, None)
        .selected(selected.is_none())
        .labeled(if font { "" } else { "ban" }, clear_label)
        .px(px(6.))
        .when(selected.is_none(), |button| {
            button.child(icon("check", 14.))
        });
    let grid = col().children((0..6).map(|shade| {
        row().children(
            theme[..10]
                .iter()
                .copied()
                .enumerate()
                .map(|(index, color)| {
                    let label = theme_name(index);
                    let label = if shade == 0 {
                        label
                    } else {
                        format!("{label}, shade {shade}")
                    };
                    let color = theme_color(color, shade);
                    let key = ("sheets-theme-color", shade * 10 + index);
                    swatch(&panel, key, label, color, &mut selected, &fills)
                }),
        )
    }));
    let standard = row().children(STANDARD_COLORS.into_iter().enumerate().map(
        |(index, (label, color))| {
            swatch(
                &panel,
                ("sheets-standard-color", index),
                label.into(),
                color,
                &mut selected,
                &fills,
            )
        },
    ));
    let more = panel.target.editor.clone();
    let more = action_button("sheets-color-more", "More colors…", move |_, w, cx| {
        let _ = more.update(cx, |view, cx| view.custom_sheet_color(base, w, cx));
    })
    .labeled("palette", "More colors…")
    .justify_start();
    body.child(
        row()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child(if font { "Font color" } else { "Cell fill" }),
            )
            .child(clear),
    )
    .child(palette_heading("Theme colors", c))
    .child(grid)
    .child(palette_heading("Standard colors", c).mt(px(4.)))
    .child(standard)
    .child(div().h(px(1.)).bg(c.line).mt(px(4.)))
    .when(font, |body| {
        let editor = panel.target.editor.clone();
        let toggle = move |cx: &mut App| {
            let _ = editor.update(cx, |view, cx| {
                view.sheets.color_picker.contrast = !view.sheets.color_picker.contrast;
                cx.notify();
            });
        };
        let keyboard_toggle = toggle.clone();
        body.child(
            ui::control("sheets-color-contrast", "High contrast only", c)
                .debug_selector(|| "sheets-color-contrast".into())
                .role(Role::CheckBox)
                .aria_toggled(contrast.into())
                .without_pressed_fill()
                .on_click(move |_, _, cx| toggle(cx))
                .on_key_down(move |event, w, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        keyboard_toggle(cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .w_full()
                .h(px(27.))
                .px(px(3.))
                .gap(px(8.))
                .justify_start()
                .child(ui::inspector::toggle_mark(contrast, c))
                .child("High contrast only"),
        )
    })
    .child(more)
}

fn choose_button(
    panel: &OpenPalette,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: Option<u32>,
) -> Button {
    let editor = panel.target.editor.clone();
    let drag = editor.clone();
    action_button(id, label, move |_, w, cx| {
        let _ = editor.update(cx, |view, cx| view.choose_sheet_color(value, w, cx));
    })
    .on_mouse_up(MouseButton::Left, move |_, w, cx| {
        let _ = drag.update(cx, |view, cx| {
            if view
                .sheets
                .color_picker
                .active
                .as_ref()
                .is_some_and(|panel| matches!(panel.interaction, ColorInteraction::Drag))
            {
                cx.stop_propagation();
                view.choose_sheet_color(value, w, cx);
            }
        });
    })
}

fn swatch(
    panel: &OpenPalette,
    id: (&'static str, usize),
    label: String,
    color: u32,
    selected: &mut Option<u32>,
    fills: &HashSet<u32>,
) -> Button {
    let label = format!("{label} · #{color:06X}");
    let checked = selected.take_if(|value| *value == color).is_some();
    choose_button(panel, id, label.clone(), Some(color))
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .tip(label)
        .enabled(supports_color(color, fills))
        .flex_1()
        .min_w_0()
        .h(px(28.))
        .color_option(rgb(color), CHIP, checked)
}

fn custom_body(
    body: Div,
    panel: &OpenPalette,
    input: &Entity<InputState>,
    mut selected: Option<u32>,
    fills: &HashSet<u32>,
    cx: &App,
) -> Div {
    let color = parse_hex(&input.read(cx).value());
    let editor = panel.target.editor.clone();
    let back = action_button("sheets-color-back", "Back to colors", move |_, w, cx| {
        let _ = editor.update(cx, |view, cx| {
            if let Some(panel) = &mut view.sheets.color_picker.active {
                panel.custom = None;
                w.focus(&panel.focus, cx);
                cx.notify();
            }
        });
    });
    CustomColor {
        input,
        label: if panel.tool == FontColor {
            "Font color in hexadecimal"
        } else {
            "Cell fill in hexadecimal"
        },
        back,
        apply: choose_button(panel, "sheets-color-apply", "Apply color", color),
    }
    .render(
        body,
        |color| supports_color(color, fills),
        |index, color| {
            swatch(
                panel,
                ("sheets-custom-color", index),
                "Custom color".into(),
                color,
                &mut selected,
                fills,
            )
        },
        cx,
    )
}

pub(in crate::render) fn theme_color(color: u32, shade: usize) -> u32 {
    if shade == 0 {
        return color;
    }
    let mut hsl: Hsla = rgb(color).into();
    hsl.l = theme_lightness(f64::from(hsl.l), shade) as f32;
    let color: Rgba = hsl.into();
    ui::color::color_number([color.r, color.g, color.b].map(f64::from))
}

fn supports_color(color: u32, fills: &HashSet<u32>) -> bool {
    fills
        .iter()
        .all(|&fill| ui::theme::contrast_ratio(rgb(color), rgb(fill)) >= 4.5)
}

fn fill_colors(view: &OfficeView, target: &StyleTarget) -> HashSet<u32> {
    if let (Some(book), Some(Target::Cell(sheet, ..)), Some(range)) =
        (view.workbook_session(), target.cell, target.range)
        && let Ok(styles) = book.range_cell_styles(sheet, range.first, range.last)
    {
        return styles
            .map(|style| style.and_then(|style| style.fill).unwrap_or(0xffffff))
            .collect();
    }
    HashSet::from([0xffffff])
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AppContext as _, ClipboardItem, HeadlessAppContext, Keystroke, MouseButton, MouseDownEvent,
        MouseUpEvent, PlatformInput, TestAppContext, VisualTestContext, px, size,
    };
    use ui::Colors;

    use super::{OfficeView, Target};

    #[test]
    fn sheet_font_and_color_pickers_apply_changes() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_SHEETS_COLOR_CAPTURE").map(PathBuf::from);
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
        }
        let prepared = std::env::var_os("SKAF_SHEETS_INPUT")
            .map(|input| crate::PreparedOffice::open(input.into()))
            .transpose()?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx
            .open_window(size(px(1440.), px(750.)), |w, cx| {
                ui::theme::set_theme(
                    Colors::new(false),
                    ui::theme::DEFAULT_FONT_FAMILY.into(),
                    w,
                    cx,
                );
                let view = cx.new(|cx| OfficeView::workbook_tab(prepared, w, cx));
                editor = Some(view.clone());
                cx.new(|cx| crate::Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut selector_app = TestAppContext::single();
        selector_app.app = cx.app.clone();
        let mut selectors = VisualTestContext::from_window(window, &selector_app);
        let render = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(output) = &output {
                cx.capture_screenshot(window)?.save(output.join(name))?;
            }
            Ok(())
        };
        let click = |cx: &mut HeadlessAppContext,
                     selectors: &mut VisualTestContext,
                     name: &'static str,
                     frame: &str|
         -> anyhow::Result<()> {
            let position = selectors
                .debug_bounds(name)
                .ok_or_else(|| anyhow::anyhow!("Missing {name}"))?
                .center();
            cx.update_window(window, |_, w, cx| {
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })?;
            render(cx, frame)
        };
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 0), w, cx);
                view.sheets.grid.focus(w, cx);
            });
        })?;
        render(&mut cx, "01-sheet.png")?;
        click(&mut cx, &mut selectors, "sheets-font", "02-font-family.png")?;
        assert!(selectors.debug_bounds("sheets-font-search").is_some());
        cx.update_window(window, |_, w, cx| {
            w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
        })?;
        render(&mut cx, "03-font-closed.png")?;
        click(
            &mut cx,
            &mut selectors,
            "sheets-font-size-options",
            "04-font-size.png",
        )?;
        click(
            &mut cx,
            &mut selectors,
            "sheets-font-size-option-7",
            "05-size-applied.png",
        )?;

        click(
            &mut cx,
            &mut selectors,
            "sheets-font-color-corner",
            "06-palette.png",
        )?;
        click(&mut cx, &mut selectors, "sheets-color-more", "07-hex.png")?;
        let first = selectors.debug_bounds("sheets-custom-color-0").unwrap();
        let last = selectors.debug_bounds("sheets-custom-color-49").unwrap();
        assert!(first.top() < last.top() && first.left() < last.left());
        click(
            &mut cx,
            &mut selectors,
            "sheets-custom-color-20",
            "08-color-applied.png",
        )?;
        let color = cx.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            let style = book.resolved_cell_style(0, 0, 0).unwrap();
            assert_eq!(style.font.size_pt, Some(18.));
            style.font.color.unwrap()
        });
        assert_ne!(color, 0);

        click(
            &mut cx,
            &mut selectors,
            "sheets-font-color-corner",
            "09-last-color.png",
        )?;
        click(
            &mut cx,
            &mut selectors,
            "sheets-color-more",
            "10-hex-swatch-value.png",
        )?;
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("#175AC7".into())));
        cx.update_window(window, |_, w, cx| {
            let paste = if cfg!(target_os = "macos") {
                "cmd-v"
            } else {
                "ctrl-v"
            };
            w.dispatch_keystroke(Keystroke::parse(paste).unwrap(), cx);
        })?;
        render(&mut cx, "11-hex-edited.png")?;
        click(
            &mut cx,
            &mut selectors,
            "sheets-color-apply",
            "12-hex-applied.png",
        )?;
        cx.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(
                book.resolved_cell_style(0, 0, 0).unwrap().font.color,
                Some(0x175ac7)
            );
        });
        Ok(())
    }
}
