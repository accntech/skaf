//! Paper formats are geometry. The printer's stock list can change without resizing a document.
use super::*;
use skaf_docs::{MAX_PAGE_SIDE, MIN_PAGE_SIDE};

#[derive(Clone, Debug)]
pub(super) struct Paper {
    name: String,
    size: (f32, f32),
}

impl Paper {
    pub(super) fn matches((a, b): (f32, f32), (x, y): (f32, f32)) -> bool {
        (a.min(b) - x.min(y)).abs() < 0.5 && (a.max(b) - x.max(y)).abs() < 0.5
    }

    fn catalog(media: Vec<(String, f32, f32)>) -> Vec<Self> {
        let mut papers: Vec<_> = skaf_docs::PAPER_SIZES
            .iter()
            .map(|&(name, w, h)| Self {
                name: name.into(),
                size: (w, h),
            })
            .collect();
        // Keep the first choices stable even with no printer or a very long driver list.
        let common = ["Letter", "Long Bond", "Legal", "A3", "A4", "A5"];
        papers.sort_by_key(|p| {
            common
                .iter()
                .position(|&n| n == p.name)
                .unwrap_or(common.len())
        });
        for (name, w, h) in media {
            if [w, h]
                .into_iter()
                .all(|v| (MIN_PAGE_SIDE..=MAX_PAGE_SIDE).contains(&v))
                && !papers.iter().any(|paper| Self::matches(paper.size, (w, h)))
            {
                papers.push(Self { name, size: (w, h) });
            }
        }
        papers
    }
}

impl PageSetup {
    pub(super) fn refresh_papers<Editor: crate::Host>(
        &mut self,
        id: WordId,
        cx: &mut Context<Editor>,
    ) {
        if self.papers.is_empty() {
            self.papers = Paper::catalog(Vec::new());
        }
        let request = cx.background_spawn(async { Paper::catalog(Editor::printer_papers()) });
        let task = cx.spawn(async move |this, cx| {
            let papers = request.await;
            _ = this.update(cx, |editor, cx| {
                if let Some(tab) = editor.words_mut().tabs.get_mut(&id) {
                    tab.fields.page_setup.papers = papers;
                    tab.fields.page_setup.discovery = Discovery::Ready;
                    cx.notify();
                }
            });
        });
        self.discovery = Discovery::Querying { _task: task };
    }
}

pub(in crate::word) trait WordInspectorPageSetupPaperExt: crate::Host {
    fn page_scope(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let line = row().gap(px(8.)).px(px(6.)).py(px(8.)).child(
            div()
                .text_color(c.muted)
                .text_size(px(12.))
                .child("Apply to"),
        );
        let count = tab.session.doc.sections().len();
        let range = skaf_docs::page_setup_range(&tab.session);
        let local = if range.start() == range.end() {
            format!("Section {} of {count}", range.start() + 1)
        } else {
            format!("Sections {}–{}", range.start() + 1, range.end() + 1)
        };
        let scope = match tab.fields.page_setup.scope {
            Scope::Sections if count == 1 => Scope::Document,
            scope => scope,
        };
        let title = match scope {
            Scope::Sections => &local,
            Scope::Document => "Whole document",
            Scope::Page => "This page",
        };
        let weak = cx.weak_entity();
        let id = self.active_word();
        let control = word_choice_button("word-layout-scope", "Apply to", title.to_owned())
            .debug_selector(|| "word-layout-scope".into())
            .reveal_on_focus(&tab.inspector_scroll)
            .choice_menu(move |mut menu, _, _| {
                let choices = [
                    (Scope::Sections, local.clone()),
                    (Scope::Document, "Whole document".into()),
                    (Scope::Page, "This page".into()),
                ];
                for (target, label) in choices.into_iter().skip(usize::from(count == 1)) {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(target == scope).on_click(
                        move |_, _, cx| {
                            _ = weak.update(cx, |editor, cx| {
                                if editor.active_word() == id
                                    && let Some(tab) = editor.word_mut()
                                {
                                    tab.fields.page_setup.scope = target;
                                    tab.fields.page_setup.custom = Draft::Closed;
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
                menu.accessibility_label("Apply to")
            })
            .anchor(gpui::Anchor::TopRight);
        line.child(div().flex_1().min_w_0().child(control))
    }

    fn paper_picker(
        &self,
        tab: &WordTab,
        sec: &SectionProps,
        fields: &MarginFields,
        unit: &'static str,
        c: Colors,
        cx: &Context<Self>,
    ) -> (impl IntoElement + use<Self>, String) {
        let units = tab.session.units();
        let format_size =
            move |(w, h)| format!("{} × {} {unit}", units.number(w, '.'), units.number(h, '.'));
        let setup = &tab.fields.page_setup;
        let size = (sec.page_w, sec.page_h);
        let active = setup
            .papers
            .iter()
            .position(|p| Paper::matches(p.size, size));
        let title = if setup.custom.current().is_some() {
            "Custom"
        } else if fields.mixed_size {
            "Mixed"
        } else {
            active.map_or("Custom", |i| setup.papers[i].name.as_str())
        };
        let dimensions = if fields.mixed_size {
            "Multiple sizes".into()
        } else {
            format_size(if fields.mixed_orientation {
                (size.0.min(size.1), size.0.max(size.1))
            } else {
                size
            })
        };
        let weak = cx.weak_entity();
        let id = self.active_word();
        let picker = word_choice_button("word-layout-size", "Paper size", title.to_owned())
            .debug_selector(|| "word-layout-size".into())
            .enabled(tab.command_enabled("layout.size"))
            .reveal_on_focus(&tab.inspector_scroll)
            .choice_menu(move |menu, _, cx| {
                let Some(view) = weak.upgrade() else {
                    return menu;
                };
                let editor = view.read(cx);
                let Some(tab) = editor.word() else {
                    return menu;
                };
                let setup = &tab.fields.page_setup;
                let mixed = setup.fields.as_ref().is_some_and(|f| f.mixed_size);
                let mut menu = menu
                    .accessibility_label("Paper size")
                    .max_h(px(344.))
                    .scrollable(true);
                for (i, paper) in setup.papers.iter().enumerate() {
                    if i == 6 {
                        let weak = weak.clone();
                        menu = menu
                            .separator()
                            .item(
                                PopupMenuItem::new("Custom size…").on_click(move |_, w, cx| {
                                    _ = weak.update(cx, |editor, cx| {
                                        if editor.active_word() == id
                                            && let Some(tab) = editor.word_mut()
                                            && let Some(fields) = &tab.fields.page_setup.fields
                                        {
                                            tab.fields.page_setup.custom = Draft::Editing(
                                                CustomSize::new(fields.page, &tab.session, w, cx),
                                            );
                                            cx.notify();
                                        }
                                    });
                                }),
                            )
                            .separator();
                    }
                    if i == skaf_docs::PAPER_SIZES.len() {
                        menu = menu.separator().label("From printer");
                    }
                    let weak = weak.clone();
                    let name = paper.name.clone();
                    let dims = format_size(paper.size);
                    let label = format!("{name}, {dims}");
                    let params = setup.params(
                        tab.viewport.view.page,
                        json!({"width":paper.size.0, "height":paper.size.1}),
                    );
                    let item = PopupMenuItem::element(move |_, _| {
                        row()
                            .w(px(238.))
                            .gap(px(8.))
                            .justify_between()
                            .debug_selector(move || format!("word-layout-paper-{i}"))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(dims.clone()),
                            )
                    })
                    .accessibility_label(label)
                    .checked(!mixed && active == Some(i))
                    .on_click(move |_, w, cx| {
                        _ = weak.update(cx, |editor, cx| {
                            if editor.active_word() == id
                                && let Some(tab) = editor.word_mut()
                            {
                                tab.fields.page_setup.custom = Draft::Closed;
                                editor.run_word("layout.size", params.clone(), w, cx);
                            }
                        });
                    });
                    menu = menu.item(item);
                }
                menu
            })
            .anchor(gpui::Anchor::TopRight);
        (picker, dimensions)
    }
}
impl<T: crate::Host> WordInspectorPageSetupPaperExt for T {}

trait WordInspectorPageSetupPaperLocal: crate::Host {
    fn apply_custom_size(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let Draft::Editing(draft) = &tab.fields.page_setup.custom else {
            return;
        };
        if !tab.inspector || tab.panel != Layout || !tab.command_enabled("layout.size") {
            return;
        }
        let Ok([width, height]) = draft.dimensions(tab, cx) else {
            return;
        };
        let params = tab.fields.page_setup.params(
            tab.viewport.view.page,
            json!({"width":width,"height":height,"landscape":width > height}),
        );
        tab.fields.page_setup.custom = Draft::Closed;
        self.run_word("layout.size", params, w, cx);
    }
}
impl<T: crate::Host> WordInspectorPageSetupPaperLocal for T {}

pub(super) struct CustomSize {
    inputs: [Entity<InputState>; 2],
    original: [f32; 2],
}

impl CustomSize {
    fn new<Editor: crate::Host>(
        (width, height): (f32, f32),
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let original = [width, height];
        let inputs = original.map(|v| {
            let input =
                cx.new(|cx| InputState::new(w, cx).default_value(session.units().number(v, '.')));
            cx.subscribe_in(&input, w, |editor, input, event: &InputEvent, w, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && editor
                        .word()
                        .and_then(|t| t.fields.page_setup.custom.current())
                        .is_some_and(|d| d.inputs.contains(input))
                {
                    editor.apply_custom_size(w, cx);
                }
                cx.notify();
            })
            .detach();
            input
        });
        Self { inputs, original }
    }

    fn dimensions(&self, tab: &WordTab, cx: &App) -> Result<[f32; 2], (Option<usize>, String)> {
        let units = tab.session.units();
        let mut values = self.original;
        for (i, value) in values.iter_mut().enumerate() {
            let raw = self.inputs[i].read(cx).value();
            if raw.trim() != units.number(*value, '.') {
                *value = skaf_docs::parse_measure(&raw, units)
                    .filter(|v| (MIN_PAGE_SIDE..=MAX_PAGE_SIDE).contains(v))
                    .ok_or_else(|| {
                        (
                            Some(i),
                            format!(
                                "Enter a {} from {} to {}.",
                                ["width", "height"][i],
                                units.format(MIN_PAGE_SIDE),
                                units.format(MAX_PAGE_SIDE)
                            ),
                        )
                    })?;
            }
        }
        let [width, height] = values;
        let range = tab
            .fields
            .page_setup
            .fields
            .as_ref()
            .map(|fields| fields.sections.clone())
            .unwrap_or(0..=0);
        for &(_, section) in &tab.session.doc.sections()[range] {
            let mut target = section.clone();
            target.set_landscape(width > height);
            let [top, bottom, left, right] = margins(&target);
            if !skaf_docs::margins_fit(
                (width, height),
                (top.abs(), bottom.abs(), left, right),
                target.gutter,
            ) {
                return Err((None, "Reduce the margins or choose a larger sheet.".into()));
            }
        }
        Ok(values)
    }

    pub(super) fn controls<Editor: crate::Host>(
        &self,
        tab: &WordTab,
        unit: &'static str,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let error = self.dimensions(tab, cx).err();
        let fields = row()
            .mx(px(-6.))
            .children(
                ["Width", "Height"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let id = ["word-layout-width", "word-layout-height"][i];
                        let value = ::ui::NumberControl::new(&self.inputs[i], label, unit)
                            .invalid(error.as_ref().is_some_and(|(field, _)| *field == Some(i)))
                            .range(
                                (MIN_PAGE_SIDE / tab.session.units().pt_per_unit()) as f64,
                                (MAX_PAGE_SIDE / tab.session.units().pt_per_unit()) as f64,
                                if tab.session.units().pt_per_unit() >= 12. {
                                    0.1
                                } else {
                                    1.
                                },
                            )
                            .build();
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(6.))
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(label),
                            )
                            .child(div().debug_selector(move || id.into()).child(value))
                    }),
            );
        let cancel = action_button(
            "word-layout-size-cancel",
            "Cancel",
            cx.listener(|editor, _, _, cx| {
                if let Some(tab) = editor.word_mut() {
                    tab.fields.page_setup.custom = Draft::Closed;
                }
                cx.notify();
            }),
        )
        .outline()
        .flex_1()
        .h(px(30.))
        .child("Cancel");
        let apply = action_button(
            "word-layout-size-apply",
            "Apply size",
            cx.listener(|editor, _, w, cx| {
                editor.apply_custom_size(w, cx);
            }),
        )
        .primary()
        .enabled(error.is_none())
        .flex_1()
        .h(px(30.))
        .child("Apply size");
        col()
            .gap(px(4.))
            .child(fields)
            .when_some(error, |body, (_, message)| {
                body.child(
                    div()
                        .debug_selector(|| "word-layout-size-error".into())
                        .text_size(px(12.))
                        .text_color(c.danger)
                        .child(message),
                )
            })
            .child(row().gap(px(6.)).child(cancel).child(apply))
    }
}

#[cfg(test)]
mod tests {
    use super::Paper;
    #[test]
    fn page_setup_merges_driver_geometry_with_standard_sizes() {
        let papers = Paper::catalog(vec![
            ("Folio".into(), 612., 936.),
            ("US Letter".into(), 612., 792.),
            ("Photo".into(), 288., 432.),
            ("Photo Borderless".into(), 288., 432.),
            ("Unsupported".into(), 612., 2000.),
        ]);
        assert_eq!(papers.len(), skaf_docs::PAPER_SIZES.len() + 1);
        assert_eq!(papers[1].name, "Long Bond");
        assert!(Paper::matches(papers[1].size, (936., 612.)));
        assert_eq!(papers.last().unwrap().name, "Photo");
    }
}
