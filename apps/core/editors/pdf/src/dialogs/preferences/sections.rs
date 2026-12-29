use super::*;

impl PanelView<'_> {
    pub(super) fn general(&self) -> Div {
        let p = &self.setup.draft;
        let mut startup = vec![
            (Startup::Home, "Home"),
            (Startup::New, FileFormat::Pdf.new_label()),
            (Startup::NewDocument, FileFormat::Docs.new_label()),
            (Startup::NewSheet, FileFormat::Sheets.new_label()),
            (Startup::NewSlide, FileFormat::Slides.new_label()),
        ];
        if p.remember_recent {
            startup.push((Startup::Restore, "Restore tabs"));
        }
        col()
            .flex_none()
            .child(self.group(
                "Startup",
                [self.choices("On launch", p.startup, startup, |p, v| p.startup = v)],
            ))
            .child(self.hint(match p.startup {
                Startup::Restore => {
                    "Reopen files from the last session that are still in your recent list."
                }
                Startup::New => "Open the New PDF dialog when you launch without a file.",
                Startup::NewDocument => "Start with a blank Word document.",
                Startup::NewSheet => "Open a blank workbook in a new window.",
                Startup::NewSlide => "Open a title slide in a new window.",
                _ if !p.remember_recent => {
                    "Enable recent files in Privacy to restore tabs on launch."
                }
                _ => "Start on Home when you launch without a file.",
            }))
            .child(self.group(
                "New documents",
                [
                    self.choices(
                        "Paper size",
                        p.editing.paper,
                        Paper::ALL.map(|size| (size, size.label())),
                        |p, v| p.editing.paper = v,
                    ),
                    self.choices(
                        "Orientation",
                        p.editing.landscape,
                        [(false, "Portrait"), (true, "Landscape")],
                        |p, v| p.editing.landscape = v,
                    ),
                ],
            ))
            .child(self.group(
                "Workspace at launch",
                [
                    self.toggle(
                        "Show navigation sidebar",
                        self.setup.draft.reading.show_sidebar,
                        |p, v| p.reading.show_sidebar = v,
                    ),
                    self.toggle(
                        "Show tools panel",
                        self.setup.draft.reading.show_tools,
                        |p, v| p.reading.show_tools = v,
                    ),
                ],
            ))
    }

    pub(super) fn reading(&self) -> Div {
        let p = &self.setup.draft;
        col()
            .flex_none()
            .child(self.group(
                "Opening PDFs and Docs",
                [
                    self.choices(
                        "Page layout",
                        p.reading.continuous,
                        [(false, "Single page"), (true, "Continuous")],
                        |p, v| p.reading.continuous = v,
                    ),
                    self.choices(
                        "Default zoom",
                        p.reading.zoom,
                        [
                            (DefaultZoom::FitPage, "Fit page"),
                            (DefaultZoom::FitWidth, "Fit width"),
                            (DefaultZoom::ActualSize, "Actual size"),
                        ],
                        |p, v| p.reading.zoom = v,
                    ),
                ],
            ))
            .when(p.remember_recent, |s| {
                s.child(self.group(
                    "Reading history",
                    [
                        self.toggle(
                            "Remember last page",
                            self.setup.draft.reading.remember_page,
                            |p, v| p.reading.remember_page = v,
                        ),
                        self.toggle(
                            "Remember zoom per document",
                            self.setup.draft.reading.remember_zoom,
                            |p, v| p.reading.remember_zoom = v,
                        ),
                    ],
                ))
            })
            .when(!p.remember_recent, |s| {
                s.child(
                    self.hint("Enable recent files in Privacy to remember the last page and zoom."),
                )
            })
            .child(self.group(
                "Canvas",
                [
                    self.field("Background color", &self.setup.canvas, None),
                    self.choices(
                        "Page toolbar",
                        p.reading.auto_hide_page_toolbar,
                        [(false, "Normal"), (true, "Auto-hide")],
                        |p, v| p.reading.auto_hide_page_toolbar = v,
                    ),
                    self.toggle(
                        "Keep Focus Mode toolbar visible",
                        self.setup.draft.reading.always_show_focus_toolbar,
                        |p, v| p.reading.always_show_focus_toolbar = v,
                    ),
                ],
            ))
            .when(p.reading.auto_hide_page_toolbar, |s| {
                s.child(
                    self.hint(
                        "Move the pointer to the bottom of the page area to show the toolbar.",
                    ),
                )
            })
            .child(self.hint(
                "Enter a hex color for the area around the page. Leave blank to follow the theme.",
            ))
    }

    pub(super) fn editing(&self) -> Div {
        let p = &self.setup.draft;
        col()
            .flex_none()
            .child(self.group(
                "Typing",
                [self.toggle("Auto correct", p.editing.autocorrect, |p, v| {
                    p.editing.autocorrect = v
                })],
            ))
            .child(self.hint("Also starts bulleted and numbered lists as you type in Docs."))
            .child(self.group(
                "Annotations",
                [
                    self.field("Comment author", &self.setup.author, None),
                    self.toggle(
                        "Remember tool styles",
                        self.setup.draft.editing.remember_markup_styles,
                        |p, v| p.editing.remember_markup_styles = v,
                    ),
                    self.line(
                        "Annotation styles",
                        self.action("clear-styles", "Reset styles", |s| s.reset_styles = true),
                    ),
                ],
            ))
            .child(self.hint("The author name appears in new comments. Leave blank to use “User”."))
            .child(self.group(
                "Canvas alignment",
                [
                    self.toggle("Show grid", self.setup.draft.alignment.grid, |p, v| {
                        p.alignment.grid = v
                    }),
                    self.choices(
                        "Grid spacing",
                        p.alignment.spacing,
                        alignment::Spacing::ALL,
                        |p, v| p.alignment.spacing = v,
                    ),
                    self.toggle(
                        "Snap to grid",
                        self.setup.draft.alignment.snap_grid,
                        |p, v| p.alignment.snap_grid = v,
                    ),
                    self.toggle(
                        "Snap to page",
                        self.setup.draft.alignment.snap_page,
                        |p, v| p.alignment.snap_page = v,
                    ),
                ],
            ))
    }

    pub(super) fn saving(&self) -> Div {
        let p = &self.setup.draft;
        let reveal = if cfg!(target_os = "macos") {
            "Show exports in Finder"
        } else {
            "Show exports in folder"
        };
        let open = ::ui::action_button(
            "show-recovery",
            "Open recovery folder",
            self.cx.listener(|e, _, w, cx| match Recovery::folder() {
                Ok(path) => cx.reveal_path(&path),
                Err(err) => e.error(err, w, cx),
            }),
        )
        .outline()
        .h(px(32.))
        .px(px(10.))
        .child("Show folder");
        let intervals = [
            (0, "Off"),
            (1, "Every minute"),
            (5, "Every 5 minutes"),
            (10, "Every 10 minutes"),
            (15, "Every 15 minutes"),
        ];
        let folders = [
            (Destination::Ask, "Ask each time"),
            (Destination::DocumentFolder, "Document folder"),
            (Destination::LastUsed, "Last used"),
        ];
        let formats = [
            (ImageKind::Png, "PNG"),
            (ImageKind::Jpeg, "JPEG"),
            (ImageKind::Tiff, "TIFF"),
        ];
        let mut image_rows = vec![
            self.choices("Format", p.saving.image_format, formats, |p, v| {
                p.saving.image_format = v
            }),
            self.field("Resolution", &self.setup.dpi, Some(Field::Dpi)),
        ];
        if p.saving.image_format == ImageKind::Jpeg {
            image_rows.push(self.field("JPEG quality", &self.setup.quality, Some(Field::Quality)));
        }
        image_rows.push(self.toggle(
            "Remember last export options",
            p.saving.remember_export_options,
            |p, v| p.saving.remember_export_options = v,
        ));
        let recovery_hint = "After a crash, open a recovery file from this folder and save a copy. Recovery covers PDFs, Word documents, Sheets and Slides.";
        col()
            .flex_none()
            .child(self.group(
                "Crash recovery",
                [
                    self.choices("Save copies", p.recovery_minutes, intervals, |p, v| {
                        p.recovery_minutes = v
                    }),
                    self.line("Recovery files", open),
                ],
            ))
            .child(self.hint(recovery_hint))
            .child(self.group(
                "Save and export",
                [
                    self.choices("Default folder", p.saving.destination, folders, |p, v| {
                        p.saving.destination = v
                    }),
                    self.toggle(reveal, p.saving.reveal_export, |p, v| {
                        p.saving.reveal_export = v
                    }),
                ],
            ))
            .child(self.group("Image exports", image_rows))
    }

    pub(super) fn privacy(&self) -> Div {
        let p = &self.setup.draft;
        let history = Switch::new("remember-recent")
            .accessibility_label("Remember recent files")
            .checked(p.remember_recent)
            .on_change(self.cx.listener(|e, value: &bool, w, cx| {
                change(e, w, cx, |s, _| {
                    s.draft.remember_recent = *value;
                    if !value && s.draft.startup == Startup::Restore {
                        s.draft.startup = Startup::Home;
                    }
                })
            }));
        let mut rows = vec![self.line("Remember recent files", history)];
        if p.remember_recent {
            rows.push(self.field(
                "Recent file limit",
                &self.setup.limit,
                Some(Field::RecentLimit),
            ));
        }
        rows.push(
            self.line(
                "Files and reading positions",
                self.action("clear-history", "Clear history", |s| {
                    s.draft.clear_history()
                })
                .enabled(!p.recent.is_empty()),
            ),
        );
        let hint = if p.remember_recent {
            "Turning off history clears recent files, saved positions and the list of tabs to restore. Files stay on disk."
        } else {
            "File history and saved reading positions are off."
        };
        col()
            .flex_none()
            .child(self.group("Local history", rows))
            .child(self.hint(hint))
            .child(
                self.group(
                    "Saved preferences",
                    [
                        self.line(
                            "Last export folder",
                            self.action("forget-folder", "Forget folder", |s| {
                                s.draft.saving.last_folder = None
                            })
                            .enabled(p.saving.last_folder.is_some()),
                        ),
                        self.line(
                            "Printer presets",
                            self.action("forget-printers", "Clear presets", |s| {
                                s.draft.printing.clear();
                                s.draft.last_printer = None;
                            })
                            .enabled(!p.printing.is_empty()),
                        ),
                    ],
                ),
            )
            .child(
                self.group(
                    "Document security",
                    [self.line(
                        "Embedded JavaScript",
                        row()
                            .gap(px(6.))
                            .text_color(self.c.muted)
                            .child(icon("lock-keyhole", 15.))
                            .child("Disabled"),
                    )],
                ),
            )
    }

    pub(super) fn about(&self) -> Div {
        col()
            .flex_none()
            .items_center()
            .text_center()
            .min_h(relative(1.))
            .justify_center()
            .py(px(24.))
            .gap(px(6.))
            .child(::ui::brand_icon(88.))
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(self.c.muted)
                    .child(format!(
                        "Version {}",
                        skaf_pdf_engine::build_info::version()
                    )),
            )
            .child(
                col()
                    .w_full()
                    .max_w(px(360.))
                    .mt(px(14.))
                    .gap(px(4.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("An open-source office suite"),
                    )
                    .child(div().child("Edit PDFs and Word documents on your computer."))
                    .child(
                        div()
                            .text_color(self.c.muted)
                            .child("Edit workbook cells and slide text in separate windows."),
                    ),
            )
            .child(
                self.hint("© 2026 Skaf contributors · MIT License")
                    .mt(px(16.)),
            )
    }

    pub(super) fn accessibility(&self) -> Div {
        let mut display = vec![
            self.toggle("Reduce motion", self.setup.draft.reduce_motion, |p, v| {
                p.reduce_motion = v
            }),
            self.toggle(
                "Increase interface contrast",
                self.setup.draft.increase_contrast,
                |p, v| p.increase_contrast = v,
            ),
        ];
        #[cfg(target_os = "macos")]
        display.push(self.choices(
            "Markup crosshair",
            self.setup.draft.crosshair,
            [
                (None, "Use Caps Lock"),
                (Some(true), "Always"),
                (Some(false), "Never"),
            ],
            |p, v| p.crosshair = v,
        ));
        let key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let hint = "The system’s Reduce Motion preference is always respected. Contrast affects the interface only.";
        col()
            .flex_none()
            .child(self.group("Display and interaction", display))
            .child(self.hint(hint))
            .child(
                self.group(
                    "Keyboard shortcuts",
                    [
                        ("Settings", ","),
                        ("Find a command", "K"),
                        ("Find in document", "F"),
                        ("Go to page", "L"),
                        ("Fit page", "0"),
                    ]
                    .map(|(label, letter)| {
                        self.line(
                            label,
                            div()
                                .text_color(self.c.muted)
                                .child(format!("{key}{letter}")),
                        )
                    }),
                ),
            )
    }
}
