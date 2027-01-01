//! Preview the same PDF edit that Apply uses, on an isolated snapshot.
use super::*;
use crate::ui::btn;
use ::ui::surface::SurfaceExt as _;

pub(super) struct Stamp {
    range: Entity<InputState>,
    layout: usize,
    style: usize,
    opacity: usize,
    generation: Arc<AtomicU64>,
    page: usize,
    preview: StampPreview,
}

enum StampPreview {
    Empty,
    Rendering {
        ticket: u64,
        previous: Option<Arc<RenderImage>>,
    },
    Ready(Arc<RenderImage>),
    Failed {
        previous: Option<Arc<RenderImage>>,
        reason: String,
    },
}

impl StampPreview {
    fn take_image(&mut self) -> Option<Arc<RenderImage>> {
        match std::mem::replace(self, Self::Empty) {
            Self::Empty => None,
            Self::Ready(image) => Some(image),
            Self::Rendering { previous, .. } | Self::Failed { previous, .. } => previous,
        }
    }

    fn visible_image(&self) -> Option<Arc<RenderImage>> {
        match self {
            Self::Ready(image) => Some(image.clone()),
            Self::Rendering { previous, .. } => previous.clone(),
            Self::Empty | Self::Failed { .. } => None,
        }
    }

    fn failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    fn problem(&self) -> Option<&str> {
        match self {
            Self::Failed { reason, .. } => Some(reason),
            _ => None,
        }
    }

    fn rendering(&self) -> bool {
        matches!(self, Self::Rendering { .. })
    }
}

fn stamp_image(width: u32, height: u32, pixels: Vec<u8>) -> Result<Arc<RenderImage>, String> {
    ::ui::raster(width, height, pixels).map_err(|_| "Couldn’t render this page.".into())
}

const NUMBER_FORMATS: [&str; 4] = ["1", "Page 1", "1 of n", "Page 1 of n"];
const ALPHA: [f64; 5] = [0.1, 0.2, 0.35, 0.5, 0.75];

// The PDF engine's n token is the physical page count. For a selected range
// with a custom start, the last logical page is the useful denominator.
fn number_template(style: usize, start: u32, count: usize) -> String {
    let label = if style % 2 == 1 {
        "<<Page 1>>"
    } else {
        "<<1>>"
    };
    if style < 2 {
        label.into()
    } else {
        format!(
            "{label} of {}",
            u64::from(start) + count.saturating_sub(1) as u64
        )
    }
}

fn affected_pages(edit: &Edit) -> &[usize] {
    match edit {
        Edit::AddWatermark { pages, .. } | Edit::AddHeaderFooter { pages, .. } => pages,
        _ => &[],
    }
}

impl Editor {
    pub(super) fn make_stamp(
        &self,
        form: &Form,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stamp> {
        if !matches!(form, Form::Watermark | Form::NumberPages) {
            return None;
        }
        let range = cx.new(|cx| InputState::new(w, cx).default_value("All"));
        cx.subscribe_in(&range, w, |this, _, ev, w, cx| match ev {
            InputEvent::Change => {
                if let Some(d) = this.dialog.as_mut() {
                    d.error = None;
                }
                this.refresh_stamp(cx);
            }
            InputEvent::PressEnter { .. } => this.dispatch(Command::Accept, w, cx),
            _ => (),
        })
        .detach();
        Some(Stamp {
            range,
            layout: if matches!(form, Form::NumberPages) {
                4
            } else {
                1
            },
            style: 0,
            opacity: 2,
            generation: Default::default(),
            page: 0,
            preview: StampPreview::Empty,
        })
    }

    pub(super) fn stamp_edit(&self, d: &Dialog, cx: &App) -> Result<(usize, Edit)> {
        let settings = d.stamp.as_ref().context("Open page settings first.")?;
        let input = d
            .input
            .as_ref()
            .context("Enter the text or starting number.")?
            .read(cx)
            .value();
        let range = settings.range.read(cx).value();
        let mut pages = if range.trim().eq_ignore_ascii_case("all") {
            (0..self.count()).collect::<Vec<_>>()
        } else {
            document::pages(&range.replace('–', "-"), self.count())?
        };
        pages.sort_unstable();
        pages.dedup();
        let first = *pages.first().context("Select at least one page.")?;
        let preview_page = if pages.contains(&settings.page) {
            settings.page
        } else {
            first
        };
        let doc = self.doc().context("Open a PDF first.")?;
        let edit = if matches!(d.form, Form::Watermark) {
            ensure!(!input.trim().is_empty(), "Enter watermark text.");
            // The writer takes a single offset in points even for mixed page sizes.
            let shortest = pages
                .iter()
                .map(|&i| doc.info.pages[i].height)
                .fold(f32::INFINITY, f32::min);
            let dy = [0.20, 0., -0.20][settings.layout] * f64::from(shortest);
            Edit::AddWatermark {
                pages,
                settings: skaf_pdf_engine::Watermark {
                    text: input.to_string(),
                    opacity: ALPHA[settings.opacity],
                    rotation: [45., 0., -45.][settings.style],
                    offset: [0., dy],
                    ..Default::default()
                },
                replace: false,
                file: None,
            }
        } else {
            let start_number = d.form.parse_number(&input)? as u32;
            let mut settings_pdf = skaf_pdf_engine::HeaderFooter {
                start_number,
                font_size: 11.,
                ..Default::default()
            };
            settings_pdf.text[settings.layout] =
                number_template(settings.style, start_number, pages.len());
            Edit::AddHeaderFooter {
                pages,
                settings: settings_pdf,
                replace: false,
            }
        };
        Ok((preview_page, edit))
    }

    pub(super) fn step_stamp_preview(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(d) = self.dialog.as_ref() else {
            return;
        };
        let Ok((page, edit)) = self.stamp_edit(d, cx) else {
            return;
        };
        let pages = affected_pages(&edit);
        let Some(index) = pages.iter().position(|&p| p == page) else {
            return;
        };
        let Some(&new_page) = index
            .checked_add_signed(direction)
            .and_then(|i| pages.get(i))
        else {
            return;
        };
        let Some(stamp) = self.dialog.as_mut().and_then(|d| d.stamp.as_mut()) else {
            return;
        };
        stamp.page = new_page;
        if let Some(old) = stamp.preview.take_image() {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
        self.refresh_stamp(cx);
    }

    pub(super) fn refresh_stamp(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_ref().filter(|d| d.stamp.is_some()) else {
            return;
        };
        let job = self.stamp_edit(dialog, cx).and_then(|(page, edit)| {
            let doc = self.doc().context("Open a PDF first.")?;
            let info = &doc.info.pages[page];
            let scale = 600. / info.width.max(info.height);
            Ok((
                page,
                doc.canvas_draft_job(page, edit, scale)
                    .map_err(anyhow::Error::msg)?,
            ))
        });
        let Some(stamp) = self.dialog.as_mut().and_then(|d| d.stamp.as_mut()) else {
            return;
        };
        let token = stamp.generation.clone();
        let ticket = token.fetch_add(1, Ordering::Relaxed) + 1;
        let mut previous = stamp.preview.take_image();
        let (page, build) = match job {
            Ok(value) => value,
            Err(error) => {
                stamp.preview = StampPreview::Failed { previous, reason: error.to_string() };
                cx.notify();
                return;
            }
        };
        if stamp.page != page
            && let Some(old) = previous.take()
        {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
        stamp.page = page;
        stamp.preview = StampPreview::Rendering { ticket, previous };
        let timer = cx.background_executor().timer(Duration::from_millis(130));
        let running = cx.background_spawn(async move {
            timer.await;
            if token.load(Ordering::Relaxed) != ticket {
                return None;
            }
            let result = build().and_then(|(rendered, _, _)| {
                stamp_image(rendered.width, rendered.height, rendered.rgba.to_vec())
            });
            Some((token, result))
        });
        cx.spawn(async move |editor, cx| {
            let Some((token, result)) = running.await else {
                return;
            };
            let _ = editor.update(cx, |editor, cx| {
                let Some(stamp) = editor.dialog.as_mut().and_then(|d| d.stamp.as_mut()) else {
                    return;
                };
                if !Arc::ptr_eq(&stamp.generation, &token)
                    || token.load(Ordering::Relaxed) != ticket
                    || !matches!(stamp.preview, StampPreview::Rendering { ticket: active, .. } if active == ticket)
                {
                    return;
                }
                let previous = stamp.preview.take_image();
                match result {
                    Ok(image) => {
                        stamp.preview = StampPreview::Ready(image);
                        if let Some(old) = previous {
                            cx.defer(move |cx| cx.drop_image(old, None));
                        }
                    }
                    Err(reason) => stamp.preview = StampPreview::Failed { previous, reason },
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn stamp_controls(
        &self,
        d: &Dialog,
        compact: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let stamp = d.stamp.as_ref()?;
        let water = matches!(d.form, Form::Watermark);
        let c = self.colors();
        let choose = |id: &'static str,
                      values: &[&'static str],
                      choice: usize,
                      change: fn(&mut Stamp, usize)| {
            row()
                .w_full()
                .gap(px(3.))
                .children(values.iter().copied().enumerate().map(|(i, label)| {
                    ::ui::action_button(
                        (id, i),
                        label,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(d) = this.dialog.as_mut()
                                && let Some(s) = &mut d.stamp
                            {
                                change(s, i);
                                d.error = None;
                            }
                            this.refresh_stamp(cx);
                        }),
                    )
                    .flex_1()
                    .min_w_0()
                    .px(px(3.))
                    .h(px(32.))
                    .text_size(px(11.))
                    .outline()
                    .selected(choice == i)
                    .child(label)
                }))
        };
        let field_label = |label| div().text_size(px(12.)).text_color(c.muted).child(label);
        let group = |name, body: Div| {
            col()
                .gap(px(6.))
                .pt(px(8.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(body)
        };
        let choice_row =
            |label, choices: Div| col().gap(px(4.)).child(field_label(label)).child(choices);
        let details = d.input.as_ref().map(|input| {
            if water {
                ::ui::field(input, d.error.is_some(), |field| {
                    ::ui::input_height(field.aria_label("Watermark text"), px(32.))
                })
            } else {
                ::ui::NumberControl::new(input, "Starting number", "")
                    .invalid(d.error.is_some())
                    .height(px(32.))
                    .range(1., 1_000_000., 1.)
                    .fallback(1.)
                    .digits_only()
                    .build()
            }
        });
        let text = col()
            .gap(px(4.))
            .child(field_label(if water { "Text" } else { "Starting number" }))
            .children(details.map(|details| details.m(px(-::ui::FIELD_GUTTER))))
            .when(!water, |body| {
                body.child(choice_row(
                    "Format",
                    choose("format", &NUMBER_FORMATS, stamp.style, |s, i| s.style = i),
                ))
            });
        let position = if water {
            col()
                .gap(px(8.))
                .child(choice_row(
                    "Position",
                    choose(
                        "location",
                        &["Top", "Center", "Bottom"],
                        stamp.layout,
                        |s, i| s.layout = i,
                    ),
                ))
                .child(choice_row(
                    "Angle",
                    choose(
                        "rotation",
                        &["45°", "0°", "−45°"],
                        stamp.style,
                        |s, i| s.style = i,
                    ),
                ))
                .child(choice_row(
                    "Opacity",
                    choose(
                        "opacity",
                        &["10%", "20%", "35%", "50%", "75%"],
                        stamp.opacity,
                        |s, i| s.opacity = i,
                    ),
                ))
        } else {
            col()
                .gap(px(8.))
                .child(choice_row(
                    "Position",
                    choose("band", &["Header", "Footer"], stamp.layout / 3, |s, i| {
                        s.layout = s.layout % 3 + i * 3
                    }),
                ))
                .child(choice_row(
                    "Alignment",
                    choose(
                        "alignment",
                        &["Left", "Center", "Right"],
                        stamp.layout % 3,
                        |s, i| s.layout = s.layout / 3 * 3 + i,
                    ),
                ))
        };
        let pages = col()
            .gap(px(4.))
            .child(
                ::ui::field(&stamp.range, false, |input| {
                    ::ui::input_height(
                        input.aria_label("Pages, for example All or 1, 3-5"),
                        px(32.),
                    )
                })
                .m(px(-::ui::FIELD_GUTTER)),
            )
            .child(
                div()
                    .text_color(if stamp.preview.failed() {
                        c.danger
                    } else {
                        c.muted
                    })
                    .child(
                        stamp
                            .preview
                            .problem()
                            .unwrap_or("Use All or a page range such as 1, 3–5.")
                            .to_owned(),
                    ),
            );
        let options = col()
            .when(compact, |s| s.flex_none().w_full())
            .when(!compact, |s| s.flex_1())
            .min_w_0()
            .gap(px(12.))
            .child(group(if water { "Content" } else { "Numbering" }, text))
            .child(group(
                if water { "Appearance" } else { "Placement" },
                position,
            ))
            .child(group("Pages", pages));
        let plan = self.stamp_edit(d, cx).ok();
        let page_position = plan.as_ref().and_then(|(page, edit)| {
            let pages = affected_pages(edit);
            let index = pages.iter().position(|p| p == page)?;
            Some((*page, index, pages.len()))
        });
        let sample = match (&plan, page_position) {
            (Some((_, Edit::AddHeaderFooter { settings, .. })), Some((_, index, _))) => {
                let number = u64::from(settings.start_number) + index as u64;
                Some(
                    settings.text[stamp.layout]
                        .replace("<<Page 1>>", &format!("Page {number}"))
                        .replace("<<1>>", &number.to_string()),
                )
            }
            _ => None,
        };
        let arrow = |id, symbol, label, direction, enabled| {
            btn(id, symbol, label, Command::StepStampPreview(direction), cx)
                .size(px(32.))
                .enabled(enabled)
        };
        let picture = col()
            .w(px(154.))
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.muted)
                    .child("Preview"),
            )
            .child(
                row()
                    .justify_center()
                    .h(px(146.))
                    .w_full()
                    .squircle_frame(::ui::surface::CONTROL, c.canvas, c.line)
                    .when_some(stamp.preview.visible_image(), |s, image| {
                        s.child(
                            img(image)
                                .object_fit(ObjectFit::Contain)
                                .w(px(145.))
                                .h(px(138.)),
                        )
                    })
                    .when(stamp.preview.failed(), |s| s.child("Check settings")),
            )
            .when_some(page_position, |s, (page, index, count)| {
                s.child(
                    row()
                        .w_full()
                        .gap(px(4.))
                        .justify_between()
                        .child(arrow(
                            "stamp-previous",
                            "chevron-left",
                            "Preview previous affected page",
                            -1,
                            index > 0,
                        ))
                        .child(
                            col()
                                .items_center()
                                .text_color(c.muted)
                                .child(format!("Page {}", page + 1))
                                .child(format!("{} of {count}", index + 1)),
                        )
                        .child(arrow(
                            "stamp-next",
                            "chevron-right",
                            "Preview next affected page",
                            1,
                            index + 1 < count,
                        )),
                )
            })
            .when(stamp.preview.rendering() || sample.is_some(), |s| {
                s.child(
                    div()
                        .text_color(c.muted)
                        .child(if stamp.preview.rendering() {
                            "Updating…".into()
                        } else {
                            sample.unwrap_or_default()
                        }),
                )
            });
        Some(
            div()
                .flex()
                .when(compact, |s| s.flex_col())
                .when(!compact, |s| s.items_start())
                .gap(px(16.))
                .mt(px(12.))
                .text_size(px(12.))
                .child(options)
                .child(picture.when(compact, |s| s.self_center())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::affected_pages;
    use crate::{Command, Editor, Form, Preferences, Root};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};

    #[test]
    fn stamp_preview_preserves_alpha_and_reports_invalid_pixels() {
        let image = super::stamp_image(1, 1, vec![11, 22, 33, 44]).unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), &[33, 22, 11, 44]);
        assert_eq!(
            super::stamp_image(1, 1, vec![0; 3]).err().as_deref(),
            Some("Couldn’t render this page.")
        );
    }

    #[gpui::test]
    fn previews_visit_only_affected_pages_and_keep_the_full_edit(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(730.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            entity.unwrap().update(cx, |editor, cx| {
                let pdf = editor
                    .workspace
                    .primary
                    .session
                    .create_blank(612., 792., 5)
                    .unwrap();
                let id = editor
                    .workspace
                    .primary
                    .session
                    .open_new("Stamps.pdf", pdf)
                    .unwrap();
                editor.switch(Some(id), cx);
                for form in [Form::Watermark, Form::NumberPages] {
                    editor.dispatch(Command::Ask(form), w, cx);
                    let d = editor.dialog.as_ref().unwrap();
                    let range = d.stamp.as_ref().unwrap().range.clone();
                    range.update(cx, |s, cx| s.set_value("2, 4–5", w, cx));
                    editor.refresh_stamp(cx);
                    for (direction, expected) in [(-1, 1), (1, 3), (1, 4), (1, 4), (-1, 3)] {
                        editor.step_stamp_preview(direction, cx);
                        let d = editor.dialog.as_ref().unwrap();
                        let (shown, edit) = editor.stamp_edit(d, cx).unwrap();
                        assert_eq!(shown, expected);
                        assert_eq!(d.stamp.as_ref().unwrap().page, expected);
                        assert_eq!(affected_pages(&edit), &[1, 3, 4]);
                    }
                    assert_eq!(editor.page(), 0);
                    editor.dispatch(Command::Dismiss, w, cx);
                }
            });
        });
    }

    #[test]
    fn page_numbers_use_the_last_logical_number_in_the_selection() {
        assert_eq!(super::number_template(3, 15, 4), "<<Page 1>> of 18");
        assert_eq!(super::number_template(2, 1, 2), "<<1>> of 2");
        assert_eq!(super::number_template(1, 5, 1), "<<Page 1>>");
        assert_eq!(super::number_template(0, 1, 1), "<<1>>");
    }
}
