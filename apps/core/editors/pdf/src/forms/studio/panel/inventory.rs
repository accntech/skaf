use super::*;

struct PageFields {
    rows: Vec<(usize, usize)>,
    groups: HashMap<usize, Vec<usize>>,
}

impl Editor {
    fn page_fields(&self, doc: &Document) -> PageFields {
        let page = self.page();
        let mut rows = Vec::new();
        let mut groups = HashMap::<usize, Vec<usize>>::new();
        for target in targets(&doc.form) {
            let Some(i) = target.widget else { continue };
            let f = &doc.form[target.field];
            if f.widgets[i].page != Some(page) {
                continue;
            }
            if f.kind == FormFieldKind::Radio {
                let options = groups.entry(target.field).or_default();
                options.push(i);
                if options.len() > 1 {
                    continue;
                }
            }
            rows.push((target.field, i));
        }
        PageFields { rows, groups }
    }

    pub(super) fn field_switcher(
        &self,
        doc: &Document,
        field: &FormField,
        widget: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.studio.selected.map(|target| target.field);
        let PageFields { rows, groups } = self.page_fields(doc);
        let radio = field.kind == FormFieldKind::Radio;
        let (symbol, kind) = describe(field);
        let kind = if radio { "Radio group" } else { kind };
        let count = rows.len();
        let mut position = 0;
        let choices: Vec<_> = rows
            .into_iter()
            .enumerate()
            .map(|(pos, (index, i))| {
                let f = &doc.form[index];
                let current = selected == Some(index) && (radio || widget == i);
                if current {
                    position = pos + 1;
                }
                let label = if let Some(options) = groups.get(&index) {
                    format!(
                        "{} · {} option{}",
                        f.name,
                        options.len(),
                        if options.len() == 1 { "" } else { "s" }
                    )
                } else if f.widgets.len() > 1 {
                    format!("{} · {}", f.name, i + 1)
                } else {
                    f.name.clone()
                };
                (
                    label,
                    describe(f).0,
                    index,
                    if current { widget } else { i },
                    current,
                )
            })
            .collect();
        let editor = cx.weak_entity();
        ::ui::action_button(
            "studio-switch-field",
            format!("Switch field, {} · {position} of {count}", field.name),
            |_, _, cx| cx.stop_propagation(),
        )
        .outline()
        .h(px(32.))
        .w_full()
        .px(px(8.))
        .gap(px(8.))
        .tip("Switch field on this page")
        .reveal_on_focus(&self.studio.scroll)
        .child(icon(symbol, 16.))
        .child(div().min_w_0().flex_1().truncate().child(kind))
        .child(note(format!("{position} of {count}"), self.colors()))
        .child(icon("chevrons-up-down", 14.))
        .choice_menu(move |menu, w, _| {
            let mut menu = menu
                .accessibility_label("Fields on this page")
                .min_w(px(212.))
                .max_w(px(296.))
                .scrollable(true)
                .max_h((w.viewport_size().height - px(112.)).clamp(px(100.), px(360.)));
            for (label, symbol, index, i, checked) in &choices {
                let editor = editor.clone();
                let select = Action::Select(*index, *i);
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .icon(icon(symbol, 16.).mr(px(4.)))
                        .checked(*checked)
                        .on_click(move |_, w, cx| {
                            let _ = editor.update(cx, |e, cx| e.dispatch(Run(select), w, cx));
                        }),
                );
            }
            menu
        })
    }

    pub(super) fn field_inventory(&self, doc: &Document, cx: &Context<Self>) -> Div {
        let PageFields { rows, groups } = self.page_fields(doc);
        let c = self.colors();
        let page = self.page();
        let count = rows.len();
        let title = format!(
            "Page {} · {count} field{}",
            page + 1,
            if count == 1 { "" } else { "s" }
        );
        let mut list = col()
            .flex_none()
            .pt(px(8.))
            .px(px(6.))
            .gap(px(4.))
            .child(heading(title, c));
        if rows.is_empty() {
            return list.child(note(
                "Detect fields or choose a field type to place one.",
                c,
            ));
        }
        for (row_id, (index, i)) in rows.into_iter().enumerate() {
            let field = &doc.form[index];
            let selected = self.studio.selected.is_some_and(|t| t.field == index);
            let select = |widget: usize, label: String, symbol: &'static str| {
                let current =
                    selected && self.studio.selected.and_then(|t| t.widget) == Some(widget);
                inspector::panel_control(
                    ("studio-row", ((index as u64) << 32) | widget as u64),
                    label.clone(),
                    current,
                    c,
                    cx,
                    move |e, w, cx| e.dispatch(Run(Action::Select(index, widget)), w, cx),
                )
                .without_pressed_fill()
                .text_size(px(13.))
                .h(px(32.))
                .min_w_0()
                .w_full()
                .gap(px(8.))
                .px(px(8.))
                .reveal_on_focus(&self.studio.scroll)
                .child(icon(symbol, 16.))
                .child(div().min_w_0().flex_1().truncate().child(label))
                .when(
                    field.has(field_flags::REQUIRED) && field.kind != FormFieldKind::Radio,
                    |s| s.child(div().text_color(c.danger).child("*")),
                )
            };
            if let Some(options) = groups.get(&index) {
                let open = self.studio.expanded.contains(&index);
                list = list.child(
                    inspector::panel_control(
                        ("studio-group", row_id),
                        format!("{} · {} options", field.name, options.len()),
                        false,
                        c,
                        cx,
                        move |e, w, cx| e.dispatch(Run(Action::ToggleGroup(index)), w, cx),
                    )
                    .without_pressed_fill()
                    .text_size(px(13.))
                    .reveal_on_focus(&self.studio.scroll)
                    .aria_expanded(open)
                    .h(px(32.))
                    .w_full()
                    .px(px(8.))
                    .gap(px(8.))
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        16.,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(field.name.clone()),
                    )
                    .when(field.has(field_flags::REQUIRED), |s| {
                        s.child(div().text_color(c.danger).child("*"))
                    })
                    .child(note(options.len().to_string(), c)),
                );
                if open {
                    list = list.child(col().pl(px(16.)).gap(px(4.)).children(options.iter().map(
                        |&widget| {
                            select(
                                widget,
                                field.export_of(widget).unwrap_or("Option").into(),
                                "circle-dot",
                            )
                        },
                    )));
                }
            } else {
                list = list.child(select(i, field.name.clone(), describe(field).0));
            }
        }
        list
    }
}
