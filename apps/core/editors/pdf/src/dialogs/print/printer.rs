use super::*;

impl DriverChoice {
    pub(super) fn new(option: pdf::spool::PrinterOption) -> Option<Self> {
        let label = match option.key.to_ascii_lowercase().as_str() {
            "tonersave" | "tonersavemode" | "economode" | "inksaver" | "inksave" => {
                "Save ink / toner"
            }
            "inputslot" | "media-source" => "Paper tray",
            _ => return None,
        };
        (!option.choices.is_empty()).then_some(Self {
            label,
            option,
            selected: None,
        })
    }

    pub(super) fn setting(&self) -> Option<(String, String)> {
        let (value, _) = self.option.choices.get(self.selected?)?;
        Some((self.option.key.clone(), value.clone()))
    }

    pub(super) fn restore(&mut self, saved: &[(String, String)]) {
        self.selected = saved.iter().find_map(|(key, value)| {
            if key != &self.option.key {
                return None;
            }
            self.option
                .choices
                .iter()
                .position(|(code, _)| code == value)
        });
    }
}

impl Setup {
    pub(super) fn load_printer(
        &mut self,
        index: Option<usize>,
        presets: &PrintDefaults,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.printer = index;
        self.capabilities = PrinterCapabilities::None;
        let printer = self.printer().cloned();
        let preset = printer.as_ref().and_then(|p| presets.get(&p.name));
        if !self.changed
            && let Some(preset) = preset
        {
            self.restore_preset(preset, w, cx);
        }
        self.update_papers(Vec::new(), None, None);
        let Some(printer) = printer else { return };
        let saved_paper = preset.map(|p| p.paper.clone());
        let saved_driver = preset.map(|p| p.driver.clone()).unwrap_or_default();
        let name = printer.name.clone();
        let lookup = cx.background_spawn(async move {
            if cfg!(test) {
                return (Vec::new(), Vec::new(), None);
            }
            let mut seen = BTreeSet::new();
            let choices = pdf::spool::printer_options(&printer.name)
                .into_iter()
                .filter_map(DriverChoice::new)
                .filter(|choice| seen.insert(choice.label))
                .map(|mut choice| {
                    choice.restore(&saved_driver);
                    choice
                })
                .collect();
            let (papers, default) = pdf::spool::printer_paper_info(&printer.name);
            (choices, papers, default)
        });
        let expected = name.clone();
        let task = cx.spawn_in(w, async move |editor, cx| {
            let (choices, papers, default) = lookup.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let Some(s) = e.print_setup() else {
                        return;
                    };
                    if !matches!(&s.capabilities, PrinterCapabilities::Loading { printer, .. } if printer == &expected)
                        || s.printer().is_none_or(|p| p.name != expected)
                    {
                        return;
                    }
                    let changed = s.update_papers(papers, default, saved_paper.as_deref());
                    s.capabilities = PrinterCapabilities::Ready(choices);
                    if changed {
                        e.refresh_print(w, cx);
                    }
                    cx.notify();
                })
            });
        });
        self.capabilities = PrinterCapabilities::Loading {
            printer: name,
            _task: task,
        };
    }
}
