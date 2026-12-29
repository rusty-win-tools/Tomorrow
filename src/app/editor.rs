use super::{Confirm, Pending, Tomorrow, time};
use crate::{
    reminders::{Change, Choice, Kind, Reminder, Trigger},
    worker::{Command, Snapshot},
};
use anyhow::ensure;
use pulse_ui::{self as p, egui::*};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Draft {
    pub id: Option<u64>,
    pub kind: Kind,
    pub input: String,
    pub changed: bool,
    selected: Option<Choice>,
    message: String,
    query: String,
    picker: Option<Arc<p::Latest<Option<PathBuf>>>>,
}

impl Draft {
    pub fn new(kind: Kind) -> Self {
        Self {
            id: None,
            kind,
            input: String::new(),
            changed: false,
            selected: None,
            message: String::new(),
            query: String::new(),
            picker: None,
        }
    }

    pub fn edit(id: u64, rule: &Reminder) -> Self {
        Self {
            id: Some(id),
            input: rule.trigger.input().into(),
            selected: rule.trigger.selection(),
            message: rule.message.clone(),
            ..Self::new(rule.trigger.kind())
        }
    }

    pub fn choose(&mut self, choice: Choice) {
        self.input = match self.kind {
            Kind::Network => choice.name.clone(),
            _ => choice.key.clone(),
        };
        self.selected = Some(choice);
        self.changed = true;
    }

    fn change(&self) -> anyhow::Result<Change> {
        ensure!(!self.message.trim().is_empty(), "Enter a reminder message");
        let trigger = Trigger::from_input(self.kind, &self.input, self.selected.as_ref())?;
        Ok(Change::Save {
            id: self.id,
            message: self.message.clone(),
            trigger,
        })
    }

    fn form(&mut self, ui: &mut Ui, t: p::Palette, view: &Snapshot) {
        p::panel(ui, t, |ui| {
            ui.label(p::section("Remind me to"));
            if ui
                .add(
                    TextEdit::multiline(&mut self.message)
                        .desired_rows(3)
                        .char_limit(500)
                        .hint_text("What should you remember?")
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                self.changed = true;
            }
            ui.label(p::section("When"));
            if source_selector(ui, &mut self.kind) {
                self.changed = true;
                self.selected = None;
                self.input.clear();
                self.query.clear();
                self.picker = None;
            }
            ui.label(self.kind.condition());
            let (hint, help) = match self.kind {
                Kind::Device => (
                    "Device instance ID",
                    "Pick a present device or paste the exact Windows instance ID. Names alone do not identify a device.",
                ),
                Kind::Folder => (
                    "Absolute folder path",
                    "Match this exact File Explorer location. Opening files in an editor or a child folder does not count.",
                ),
                Kind::Network => (
                    "Network profile name",
                    "Choose a connected Windows profile to bind its ID. A typed name matches any profile with that exact name.",
                ),
            };
            if let Some(chosen) = self.picker.as_ref().and_then(|p| p.take()) {
                self.picker = None;
                if let Some(path) = chosen {
                    self.input = path.display().to_string();
                    self.changed = true;
                }
            }
            ui.horizontal(|ui| {
                let width =
                    ui.available_width() - if self.kind == Kind::Folder { 112. } else { 10. };
                if ui
                    .add(
                        TextEdit::singleline(&mut self.input)
                            .hint_text(hint)
                            .desired_width(width),
                    )
                    .changed()
                {
                    self.selected = None;
                    self.changed = true;
                }
                if self.kind == Kind::Folder {
                    if self.picker.is_some() {
                        ui.spinner();
                    } else if ui.button("Browse…").clicked() {
                        let picker = p::Latest::new(ui.ctx());
                        self.picker = Some(picker.clone());
                        std::thread::spawn(move || {
                            picker.post(rfd::FileDialog::new().pick_folder())
                        });
                    }
                }
            });
            if let Some(choice) = &self.selected {
                let text = match self.kind {
                    Kind::Device => choice.name.clone(),
                    Kind::Network => format!("Profile ID  ·  {}", choice.key),
                    Kind::Folder => choice.key.clone(),
                };
                ui.add(Label::new(RichText::new(&text).color(t.accent)).truncate())
                    .on_hover_text(text);
            }
            ui.label(p::small(t, help));
            if let Ok(trigger) = Trigger::from_input(self.kind, &self.input, self.selected.as_ref())
            {
                let status = match trigger.present(&view.live) {
                    Some(true) => "Present now. The next return will trigger.",
                    Some(false) => "Not present. Waiting for an arrival.",
                    None => "Waiting for a reliable Windows reading.",
                };
                ui.label(RichText::new(status).color(t.accent));
            }
            if self.id.is_some() {
                ui.label(p::small(t, "Changing the target rearms this reminder."));
            }
        });
    }

    fn choices(&mut self, ui: &mut Ui, t: p::Palette, view: &Snapshot, height: f32) {
        ui.label(p::section(format!("Live now  ·  {}", self.kind.title())));
        if let Some(choice) = live_choices(ui, t, self.kind, &mut self.query, view, height) {
            self.choose(choice);
        }
    }
}

pub(super) fn source_selector(ui: &mut Ui, kind: &mut Kind) -> bool {
    let before = *kind;
    ui.horizontal_wrapped(|ui| {
        for choice in Kind::ALL {
            ui.selectable_value(kind, choice, choice.title());
        }
    });
    before != *kind
}

pub(super) fn live_choices(
    ui: &mut Ui,
    t: p::Palette,
    kind: Kind,
    query: &mut String,
    view: &Snapshot,
    height: f32,
) -> Option<Choice> {
    let choices = match view.live.get(&kind) {
        Some(Ok(choices)) => choices,
        Some(Err(_)) => {
            ui.label(p::small(
                t,
                "Reading unavailable. Tomorrow will retry automatically.",
            ));
            return None;
        }
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking Windows…");
            });
            return None;
        }
    };
    p::filter_bar(
        ui,
        t,
        query,
        "Filter live targets",
        &choices.len().to_string(),
    );
    if let Some(at) = view.checked.get(&kind) {
        ui.label(p::small(
            t,
            format!("Checked {}  ·  Select to use", time(*at)),
        ));
    }
    let mut filter = p::TextFilter::new(query);
    let visible: Vec<_> = choices
        .iter()
        .filter(|c| filter.matches(&c.name) || filter.matches(&c.key))
        .collect();
    if visible.is_empty() {
        ui.label(p::small(
            t,
            if choices.is_empty() {
                "Nothing present right now."
            } else {
                "No matching targets."
            },
        ));
        return None;
    }
    let mut selection = None;
    ScrollArea::vertical()
        .id_salt(("live", kind.title()))
        .max_height((height - 95.).max(140.))
        .show_rows(ui, 62., visible.len(), |ui, rows| {
            for i in rows {
                let choice = visible[i];
                let row =
                    p::item(ui, t, &choice.name, &choice.key, false).on_hover_text(&choice.key);
                if row.clicked() {
                    selection = Some(choice.clone());
                }
                row.context_menu(|ui| {
                    if ui.button("Use for reminder").clicked() {
                        selection = Some(choice.clone());
                        ui.close();
                    }
                    if ui.button("Copy identity").clicked() {
                        ui.ctx().copy_text(choice.key.clone());
                        ui.close();
                    }
                });
            }
        });
    selection
}

impl Tomorrow {
    pub(super) fn editor(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        let title = if self.draft.id.is_some() {
            "Edit reminder"
        } else {
            "New reminder"
        };
        let mut save = self.pending.is_none()
            && self.confirm.is_none()
            && self.draft.picker.is_none()
            && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
        p::header(ui, title, |ui| {
            ui.add_enabled_ui(self.draft.picker.is_none(), |ui| {
                save |= p::primary(ui, t, "Save reminder")
                    .on_hover_text("Ctrl+Enter")
                    .clicked();
            });
            if ui.button("Cancel").clicked() {
                if self.draft.changed {
                    self.confirm = Some(Confirm::Discard);
                } else {
                    self.draft = Draft::new(Kind::Device);
                    self.page = 0;
                }
            }
        });
        let height = ui.available_height();
        ScrollArea::vertical().id_salt("compose").show(ui, |ui| {
            if ui.available_width() >= 750. {
                ui.columns(2, |cols| {
                    self.draft.form(&mut cols[0], t, view);
                    self.draft.choices(&mut cols[1], t, view, height);
                });
            } else {
                self.draft.form(ui, t, view);
                ui.add_space(p::GAP);
                self.draft.choices(ui, t, view, 360.);
            }
        });
        if save {
            match self.draft.change() {
                Ok(change) => self.submit(Pending::Draft, Command::Apply(change)),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }
}
