mod editor;

use crate::{
    reminders::{Action, Change, Kind, Reminder, State},
    worker::{Command, Event, Snapshot, Worker},
};
use chrono::{DateTime, Local};
use editor::{Draft, live_choices, source_selector};
use pulse_ui::{self as p, eframe, egui::*};
use std::sync::Arc;

enum Confirm {
    Delete(u64),
    Startup(bool),
    Replace(Draft),
    Discard,
}

enum Pending {
    Draft,
    Rule,
    Startup,
}

enum Request {
    Edit(u64),
    Act(u64, Action),
}

pub struct Tomorrow {
    shell: p::Shell,
    worker: Worker,
    view: Option<Arc<Snapshot>>,
    page: usize,
    selected: Option<u64>,
    query: String,
    filter: usize,
    draft: Draft,
    live_kind: Kind,
    live_query: String,
    inspecting: Option<Kind>,
    pending: Option<Pending>,
    confirm: Option<Confirm>,
    fatal: Option<String>,
    error: Option<String>,
    at_sign_in: bool,
}

fn time(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .map(|v| v.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "Unknown".into())
}

fn state(rule: &Reminder) -> String {
    match rule.state {
        State::Armed if rule.previous == Some(true) => "Waiting for return".into(),
        State::Armed => "Armed".into(),
        State::Alert => "Alert".into(),
        State::Snoozed(until) => format!("Snoozed until {}", time(until)),
        State::Dismissed => "Dismissed".into(),
    }
}

fn detail(rule: &Reminder) -> String {
    format!(
        "{}  ·  {}",
        rule.trigger.kind().condition(),
        rule.trigger.name()
    )
}

fn actions(ui: &mut Ui, rule: &Reminder, id: u64, request: &mut Option<Request>) {
    if rule.state == State::Alert {
        for (label, minutes) in [("Snooze 10m", 10), ("Snooze 1h", 60)] {
            if ui.button(label).clicked() {
                *request = Some(Request::Act(id, Action::Snooze(minutes)));
            }
        }
    }
    if rule.state != State::Armed
        && ui
            .button("Rearm")
            .on_hover_text("Wait for the next new arrival or opening")
            .clicked()
    {
        *request = Some(Request::Act(id, Action::Rearm));
    }
    if rule.state != State::Dismissed
        && ui
            .button("Dismiss")
            .on_hover_text("Pause until you rearm this reminder")
            .clicked()
    {
        *request = Some(Request::Act(id, Action::Dismiss));
    }
    if ui.button("Edit").clicked() {
        *request = Some(Request::Edit(id));
    }
}

impl Tomorrow {
    pub fn new(cc: &eframe::CreationContext<'_>, shell: p::Shell) -> Self {
        let worker = Worker::spawn(shell.dir.clone(), &cc.egui_ctx, p::native::window(cc));
        Self {
            shell,
            worker,
            view: None,
            page: 0,
            selected: None,
            query: String::new(),
            filter: 0,
            draft: Draft::new(Kind::Device),
            live_kind: Kind::Device,
            live_query: String::new(),
            inspecting: None,
            pending: None,
            confirm: None,
            fatal: None,
            error: None,
            at_sign_in: std::env::args_os().any(|a| a == "--startup"),
        }
    }

    fn receive(&mut self, ctx: &Context) {
        if let Some(view) = self.worker.snapshot.take() {
            if self.view.is_none() {
                if view.alerts() > 0 {
                    self.page = 1;
                } else if self.at_sign_in {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
            self.view = Some(Arc::new(view));
        }
        while let Ok(event) = self.worker.events.try_recv() {
            match event {
                Event::Alert => {
                    self.page = 1;
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                        UserAttentionType::Critical,
                    ));
                }
                Event::Fatal(message) => self.fatal = Some(message),
                Event::Changed(result) => {
                    let pending = self.pending.take();
                    if let Err(error) = result {
                        self.error = Some(error);
                        continue;
                    }
                    match pending {
                        Some(Pending::Draft) => {
                            self.selected = self.draft.id;
                            self.draft = Draft::new(Kind::Device);
                            self.page = 0;
                            self.filter = 0;
                            self.query.clear();
                            self.shell.notice("Reminder saved");
                        }
                        Some(Pending::Startup) => self.shell.notice("Sign-in option updated"),
                        _ => self.shell.notice("Reminders updated"),
                    }
                }
            }
        }
    }

    fn submit(&mut self, pending: Pending, command: Command) {
        if self.pending.is_none() {
            self.pending = Some(pending);
            self.error = None;
            self.worker.send(command);
        }
    }

    fn compose(&mut self, draft: Draft) {
        if self.draft.changed {
            self.confirm = Some(Confirm::Replace(draft));
        } else {
            self.draft = draft;
            self.page = 2;
        }
    }

    fn handle(&mut self, view: &Snapshot, request: Option<Request>) {
        match request {
            Some(Request::Edit(id)) => {
                if let Some(rule) = view.book.rules.get(&id) {
                    self.compose(Draft::edit(id, rule));
                }
            }
            Some(Request::Act(id, Action::Delete)) => self.confirm = Some(Confirm::Delete(id)),
            Some(Request::Act(id, action)) => {
                self.submit(Pending::Rule, Command::Apply(Change::Apply(id, action)));
            }
            None => {}
        }
    }

    fn reminders(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        p::header(ui, "Reminders", |ui| {
            if p::primary(ui, t, "New reminder")
                .on_hover_text("Ctrl+N")
                .clicked()
            {
                self.compose(Draft::new(Kind::Device));
            }
            let armed = view
                .book
                .rules
                .values()
                .filter(|r| r.state == State::Armed)
                .count();
            p::badge(ui, t, &format!("{armed} armed"));
        });
        if view.book.rules.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e7e7}",
                "Remember at the right moment",
                "Choose a real change on this PC. Already connected or open? Tomorrow waits until it returns.",
            );
            p::panel(ui, t, |ui| {
                ui.label(p::section("Remind me when…"));
                ui.horizontal_wrapped(|ui| {
                    for kind in Kind::ALL {
                        if ui.button(kind.condition()).clicked() {
                            self.compose(Draft::new(kind));
                        }
                    }
                });
                ui.label(p::small(
                    t,
                    "Local only. Minimize Tomorrow to keep watching.",
                ));
            });
            return;
        }
        ui.horizontal(|ui| {
            p::search(
                ui,
                &mut self.query,
                "Find a reminder or target",
                ui.available_width() - 218.,
            );
            if p::glyph_button(ui, "\u{e711}", "Clear filter").clicked() {
                self.query.clear();
                self.filter = 0;
            }
            let labels = ["All reminders", "Armed", "Snoozed", "Dismissed"];
            ComboBox::from_id_salt("status")
                .selected_text(labels[self.filter])
                .width(144.)
                .show_ui(ui, |ui| {
                    for (i, label) in labels.iter().enumerate() {
                        ui.selectable_value(&mut self.filter, i, *label);
                    }
                });
        });
        let mut filter = p::TextFilter::new(&self.query);
        let matches: Vec<_> = view
            .book
            .rules
            .iter()
            .rev()
            .filter(|(_, rule)| {
                let visible = match self.filter {
                    1 => rule.state == State::Armed,
                    2 => matches!(rule.state, State::Snoozed(_)),
                    3 => rule.state == State::Dismissed,
                    _ => true,
                };
                visible
                    && (filter.matches(&rule.message)
                        || filter.matches(rule.trigger.name())
                        || filter.matches(rule.trigger.input()))
            })
            .collect();
        let Some((&first, _)) = matches.first().copied() else {
            p::empty(ui, t, "\u{e721}", "No matches", "Try a different filter.");
            return;
        };
        if !matches.iter().any(|(id, _)| Some(**id) == self.selected) {
            self.selected = Some(first);
        }
        let mut request = None;
        ui.spacing_mut().item_spacing.y = p::UNIT;
        let height = (ui.available_height() - 151.).max(62.);
        ScrollArea::vertical()
            .id_salt("reminders")
            .max_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, 62., matches.len(), |ui, rows| {
                for i in rows {
                    let (&id, rule) = matches[i];
                    let text = format!("{}  ·  {}", state(rule), detail(rule));
                    let row = p::item(
                        ui,
                        t,
                        &rule.message.replace('\n', " "),
                        &text,
                        Some(id) == self.selected,
                    )
                    .on_hover_text(format!("{}\n{text}", rule.message));
                    if row.clicked() || row.secondary_clicked() {
                        self.selected = Some(id);
                    }
                    if row.double_clicked() {
                        request = Some(Request::Edit(id));
                    }
                    row.context_menu(|ui| {
                        actions(ui, rule, id, &mut request);
                        if ui.button("Delete…").clicked() {
                            request = Some(Request::Act(id, Action::Delete));
                        }
                        if request.is_some() {
                            ui.close();
                        }
                    });
                }
            });
        if let Some(id) = self.selected
            && let Some(rule) = view.book.rules.get(&id)
        {
            p::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    p::badge(ui, t, &state(rule));
                    ui.add(Label::new(rule.message.replace('\n', " ")).truncate())
                        .on_hover_text(&rule.message);
                });
                let info = detail(rule);
                let identity = rule
                    .trigger
                    .selection()
                    .map_or_else(|| info.clone(), |c| c.key);
                ui.add(Label::new(p::small(t, info)).truncate())
                    .on_hover_text(identity);
                let hint = if rule.state == State::Armed && rule.previous == Some(true) {
                    "Already present. Waiting for it to leave and return.".into()
                } else if let Some(last) = rule.last_event {
                    format!("Last event  ·  {}", time(last))
                } else {
                    "No recorded arrival yet".into()
                };
                ui.label(p::small(t, hint));
                ui.horizontal_wrapped(|ui| {
                    actions(ui, rule, id, &mut request);
                    if ui.button("Delete…").clicked() {
                        request = Some(Request::Act(id, Action::Delete));
                    }
                });
            });
        }
        self.handle(view, request);
    }

    fn alerts(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        p::header(ui, "Alerts", |ui| {
            p::badge(ui, t, &format!("{} active", view.alerts()));
        });
        if view.alerts() == 0 {
            p::empty(
                ui,
                t,
                "\u{e73e}",
                "All caught up",
                "Alerts stay here until you snooze, rearm or dismiss them.",
            );
            if ui.button("View reminders").clicked() {
                self.page = 0;
            }
            return;
        }
        ui.label(p::small(
            t,
            "Rearm waits for another arrival. Dismiss pauses the rule until you rearm it.",
        ));
        let mut request = None;
        ScrollArea::vertical().id_salt("alerts").show(ui, |ui| {
            for (&id, rule) in view
                .book
                .rules
                .iter()
                .rev()
                .filter(|(_, r)| r.state == State::Alert)
            {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        p::badge(ui, t, rule.trigger.kind().condition());
                        if let Some(at) = rule.last_event {
                            ui.label(p::small(t, time(at)));
                        }
                    });
                    ui.add(Label::new(p::section(&rule.message)).wrap());
                    ui.add(Label::new(rule.trigger.name()).wrap());
                    ui.horizontal_wrapped(|ui| actions(ui, rule, id, &mut request));
                });
            }
        });
        self.handle(view, request);
    }

    fn live(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        p::header(ui, "Live now", |ui| {
            if ui.button("Refresh").on_hover_text("F5").clicked() {
                self.worker.send(Command::Refresh);
            }
        });
        ui.label(p::small(t, "Choose a current Windows context to watch its next arrival. Checked every two seconds."));
        if source_selector(ui, &mut self.live_kind) {
            self.live_query.clear();
        }
        if let Some(choice) = live_choices(
            ui,
            t,
            self.live_kind,
            &mut self.live_query,
            view,
            ui.available_height(),
        ) {
            let mut draft = Draft::new(self.live_kind);
            draft.choose(choice);
            self.compose(draft);
        }
    }

    fn settings(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        p::header(ui, "Settings", |ui| {
            if ui.button("Recheck").clicked() {
                self.worker.send(Command::Refresh);
            }
        });
        ScrollArea::vertical().id_salt("settings").show(ui, |ui| {
            p::panel(ui, t, |ui| {
                ui.label(p::section("Start at sign-in"));
                ui.label("Start minimized for your Windows account. Keep this executable in its current location.");
                match &view.startup {
                    Ok(enabled) => {
                        ui.horizontal(|ui| {
                            p::badge(ui, t, if *enabled { "Registered" } else { "Off" });
                            if ui.button(if *enabled { "Turn off…" } else { "Enable…" }).clicked() {
                                self.confirm = Some(Confirm::Startup(!enabled));
                            }
                        });
                    }
                    Err(error) => { ui.colored_label(t.warning, error); }
                }
            });
            for (title, detail) in [
                ("Watching Windows", "Minimize to keep watching; closing exits. Only armed rules and the selected live source are checked. An event must span a check. Already present contexts do not fire on launch. Alerts restore the window, flash the taskbar and use the Windows notification sound."),
                ("Matching", "Devices use the Windows Plug and Play instance ID. Folder rules match exact Explorer paths, not file activity. Network selections bind to profile IDs; typed names match any profile of that exact name. A name is not proof of a trusted network."),
                ("Local data", "Reminder messages, targets and alert states are saved on this PC as readable JSON. Unselected device, folder and network lists are not stored. No cloud account or network probes."),
                ("Keyboard", "Ctrl+N  New reminder      Ctrl+Enter  Save      Ctrl+F  Search\nF5  Recheck Windows      Ctrl+B  Toggle sidebar\nDouble-click to edit or right-click a reminder for more actions."),
            ] {
                p::panel(ui, t, |ui| {
                    ui.label(p::section(title));
                    ui.label(detail);
                });
            }
            ui.label(p::small(t, self.shell.dir.display().to_string()));
        });
    }

    fn confirm(&mut self, ctx: &Context) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        let (title, detail, action) = match confirm {
            Confirm::Delete(_) => (
                "Delete reminder?",
                "This removes the reminder and its alert history from this PC.",
                "Delete",
            ),
            Confirm::Startup(true) => (
                "Start Tomorrow at sign-in?",
                "Add a Rusty Tomorrow entry to the Run key for your Windows account. It starts minimized.",
                "Enable",
            ),
            Confirm::Startup(false) => (
                "Stop starting at sign-in?",
                "Remove this copy of Tomorrow's startup entry from your Windows account.",
                "Turn off",
            ),
            Confirm::Discard | Confirm::Replace(_) => (
                "Discard this draft?",
                "Unsaved edits in the reminder editor will be lost.",
                "Discard",
            ),
        };
        let mut accepted = false;
        let t = self.shell.t;
        if p::dialog(ctx, t, title, |ui| {
            ui.label(detail);
            ui.horizontal(|ui| {
                let cancel = ui.button("Cancel").clicked();
                accepted = p::primary(ui, t, action).clicked();
                cancel || accepted
            })
            .inner
        }) && let Some(value) = self.confirm.take()
            && accepted
        {
            match value {
                Confirm::Delete(id) => {
                    if self.draft.id == Some(id) {
                        self.draft = Draft::new(Kind::Device);
                    }
                    self.submit(
                        Pending::Rule,
                        Command::Apply(Change::Apply(id, Action::Delete)),
                    );
                }
                Confirm::Startup(enabled) => {
                    self.submit(Pending::Startup, Command::Startup(enabled))
                }
                Confirm::Replace(draft) => {
                    self.draft = draft;
                    self.page = 2;
                }
                Confirm::Discard => {
                    self.draft = Draft::new(Kind::Device);
                    self.page = 0;
                }
            }
        }
    }

    fn status(&mut self, ui: &mut Ui, view: &Snapshot) {
        let t = self.shell.t;
        if let Some(message) = self.error.clone() {
            ui.horizontal(|ui| {
                if ui.button("Dismiss").clicked() {
                    self.error = None;
                }
                ui.add(Label::new(RichText::new(&message).color(t.danger)).truncate())
                    .on_hover_text(message);
            });
        }
        if let Some(error) = &view.unsaved {
            ui.colored_label(t.danger, error);
        }
        for (kind, value) in &view.live {
            if let Err(error) = value {
                let message = format!("{} check unavailable: {error}", kind.title());
                ui.add(Label::new(RichText::new(&message).color(t.warning)).truncate())
                    .on_hover_text(message);
            }
        }
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Saving…");
            });
        } else if self.page != 1 && view.alerts() > 0 {
            ui.horizontal(|ui| {
                if p::primary(ui, t, "Review alerts").clicked() {
                    self.page = 1;
                }
                ui.label(p::small(t, format!("{} waiting for you", view.alerts())));
            });
        }
    }
}

impl eframe::App for Tomorrow {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        let alerts = self.view.as_ref().map_or(0, |v| v.alerts());
        let alert_label = if alerts == 0 {
            "Alerts".into()
        } else {
            format!("Alerts  ·  {alerts}")
        };
        let editor_label = if self.draft.id.is_some() {
            "Edit reminder"
        } else {
            "Compose"
        };
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e8fd}", "Reminders"),
                ("\u{e7e7}", &alert_label),
                ("\u{e70f}", editor_label),
                ("\u{e9d9}", "Live now"),
                ("\u{e713}", "Settings"),
            ],
            "Ctrl+N  New reminder\nF5  Check Windows",
        );
        let t = self.shell.t;
        p::body(t).show(ctx, |ui| {
            if let Some(error) = &self.fatal {
                p::empty(ui, t, "\u{e7ba}", "Reminders unavailable", error);
                ui.label(p::small(t, self.shell.dir.display().to_string()));
                return;
            }
            let Some(view) = self.view.clone() else {
                ui.spinner();
                return;
            };
            if self.confirm.is_none() && self.pending.is_none() {
                if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::N)) {
                    self.compose(Draft::new(Kind::Device));
                } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
                    self.worker.send(Command::Refresh);
                } else if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::F))
                    && !matches!(self.page, 2 | 3)
                {
                    self.page = 0;
                }
                if let Some(path) = p::dropped(ctx).into_iter().next() {
                    let mut draft = Draft::new(Kind::Folder);
                    draft.input = path.display().to_string();
                    draft.changed = true;
                    self.compose(draft);
                }
            }
            self.status(ui, &view);
            ui.add_enabled_ui(self.pending.is_none(), |ui| match self.page {
                0 => self.reminders(ui, &view),
                1 => self.alerts(ui, &view),
                2 => self.editor(ui, &view),
                3 => self.live(ui, &view),
                _ => self.settings(ui, &view),
            });
            let inspecting = match self.page {
                2 => Some(self.draft.kind),
                3 => Some(self.live_kind),
                _ => None,
            };
            if inspecting != self.inspecting {
                self.inspecting = inspecting;
                self.worker.send(Command::Inspect(inspecting));
            }
        });
        self.confirm(ctx);
        self.shell.finish(ctx);
    }
}
