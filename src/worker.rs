use crate::{
    project::{self, Report, Task},
    reminders::{
        Book, Change, Choice, Discovery, Kind, Live, Scan, ScanEffect, State, Store, Trigger,
    },
    startup, windows_state,
};
use anyhow::{Context, ensure};
use chrono::Utc;
use pulse_ui::{Latest, egui};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

pub enum Command {
    Apply(Change),
    Startup(startup::Mode, bool),
    Inspect(Option<Kind>),
    Refresh,
    Sample(Kind, Result<Vec<Choice>, String>),
    Scanned(Arc<Scan>, Result<Report, String>),
    OpenSource(u64, Task),
    Stop,
}

pub enum Event {
    Changed(Result<(), String>),
    Alert,
    Fatal(String),
}

#[derive(Clone)]
pub struct Snapshot {
    pub book: Book,
    pub live: Live,
    pub checked: BTreeMap<Kind, i64>,
    pub startup: Result<startup::Status, String>,
    pub unsaved: Option<String>,
}

impl Snapshot {
    pub fn alerts(&self) -> usize {
        self.book
            .rules
            .values()
            .filter(|v| v.state == State::Alert)
            .count()
    }
}

struct Output {
    ctx: egui::Context,
    events: Sender<Event>,
    snapshot: Arc<Latest<Snapshot>>,
    hwnd: isize,
}

impl Output {
    fn post(&self, event: Event) {
        let _ = self.events.send(event);
        self.ctx.request_repaint();
    }
}

pub struct Worker {
    commands: Sender<Command>,
    pub events: Receiver<Event>,
    pub snapshot: Arc<Latest<Snapshot>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(dir: PathBuf, ctx: &egui::Context, hwnd: isize) -> Self {
        let (commands, inbox) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let snapshot = Latest::new(ctx);
        let output = Output {
            ctx: ctx.clone(),
            events: tx,
            snapshot: snapshot.clone(),
            hwnd,
        };
        let sender = commands.clone();
        let handle = thread::spawn(move || {
            let (store, book) = match Store::open(&dir) {
                Ok(data) => data,
                Err(e) => {
                    output.post(Event::Fatal(format!(
                        "{e:#}. Nothing was overwritten. Check the data file and restart."
                    )));
                    return;
                }
            };
            thread::scope(|scope| {
                let mut sensors = BTreeMap::new();
                for kind in Kind::ALL.into_iter().filter(|kind| *kind == kind.source()) {
                    let (enable, control) = mpsc::channel();
                    sensors.insert(kind, enable);
                    let events = sender.clone();
                    scope.spawn(move || monitor(kind, control, events));
                }
                let (scans, jobs) = mpsc::channel::<Weak<Scan>>();
                scope.spawn(move || {
                    for job in jobs {
                        let Some(job) = job.upgrade() else { continue };
                        let result =
                            project::scan(Path::new(&job.path)).map_err(|e| format!("{e:#}"));
                        if sender.send(Command::Scanned(job, result)).is_err() {
                            break;
                        }
                    }
                });
                run(store, book, sensors, scans, inbox, output);
            });
        });
        Self {
            commands,
            events,
            snapshot,
            handle: Some(handle),
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.send(Command::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn monitor(kind: Kind, control: Receiver<bool>, events: Sender<Command>) {
    let mut active = false;
    let mut labels = HashMap::new();
    loop {
        active = if active {
            match control.recv_timeout(Duration::from_secs(2)) {
                Ok(value) => value,
                Err(RecvTimeoutError::Timeout) => true,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(value) = control.recv() else {
                break;
            };
            value
        };
        if !active {
            labels.clear();
            continue;
        }
        let values = windows_state::sample(kind, &mut labels).map_err(|e| format!("{e:#}"));
        if events.send(Command::Sample(kind, values)).is_err() {
            break;
        }
    }
}

fn open_source(book: &Book, id: u64, task: &Task) -> anyhow::Result<()> {
    let rule = book.rules.get(&id).context("Reminder not found")?;
    let Trigger::Project { path } = &rule.trigger else {
        anyhow::bail!("Not a project reminder")
    };
    ensure!(
        matches!(&rule.discovery, Discovery::Ready(report) if report.tasks.contains(task)),
        "Task no longer available. Recheck the project."
    );
    project::open_source(Path::new(path), task)
}

fn run(
    mut store: Store,
    book: Book,
    sensors: BTreeMap<Kind, Sender<bool>>,
    scans: Sender<Weak<Scan>>,
    inbox: Receiver<Command>,
    output: Output,
) {
    let startup_status = || startup::status().map_err(|e| format!("{e:#}"));
    let mut view = Snapshot {
        book,
        live: Live::new(),
        checked: BTreeMap::new(),
        startup: startup_status(),
        unsaved: None,
    };
    let mut inspecting = None;
    let mut active = BTreeSet::new();
    let mut effect = ScanEffect::Quiet;
    loop {
        let now = Utc::now().timestamp();
        let alert = view.book.observe(&view.live, now) || effect == ScanEffect::Alert;
        for job in view.book.take_scans() {
            let _ = scans.send(Arc::downgrade(&job));
        }
        if alert || effect == ScanEffect::Save {
            view.unsaved = store
                .save(&view.book)
                .err()
                .map(|e| format!("Alert not saved: {e:#}"));
        }
        effect = ScanEffect::Quiet;
        let wanted: BTreeSet<_> = view
            .book
            .rules
            .values()
            .filter(|v| v.watching())
            .map(|v| v.trigger.kind().source())
            .chain(inspecting.map(Kind::source))
            .collect();
        for &kind in active.symmetric_difference(&wanted) {
            let _ = sensors[&kind].send(wanted.contains(&kind));
            view.live.remove(&kind);
            view.checked.remove(&kind);
        }
        active = wanted;
        output.snapshot.post(view.clone());
        if alert {
            output.post(Event::Alert);
            windows_state::notify(output.hwnd);
        }

        // Time can only resume a snooze created from a real arrival.
        let wait = if view
            .book
            .rules
            .values()
            .any(|v| matches!(v.state, State::Snoozed(_)))
        {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(3600)
        };
        match inbox.recv_timeout(wait) {
            Err(RecvTimeoutError::Disconnected) | Ok(Command::Stop) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Command::Sample(kind, values)) if active.contains(&kind) => {
                view.live.insert(kind, values);
                view.checked.insert(kind, Utc::now().timestamp());
            }
            Ok(Command::Sample(..)) => {}
            Ok(Command::Scanned(job, report)) => {
                effect = view.book.finish_scan(&job, report, &view.live);
            }
            Ok(Command::OpenSource(id, task)) => {
                let result = open_source(&view.book, id, &task);
                output.post(Event::Changed(result.map_err(|e| format!("{e:#}"))));
            }
            Ok(Command::Inspect(kind)) => inspecting = kind,
            Ok(Command::Refresh) => {
                for kind in &active {
                    let _ = sensors[kind].send(true);
                }
                view.startup = startup_status();
            }
            Ok(Command::Apply(change)) => {
                let mut updated = view.book.clone();
                let result = updated
                    .apply(change, &view.live, Utc::now().timestamp())
                    .and_then(|()| store.save(&updated));
                if result.is_ok() {
                    view.book = updated;
                    view.unsaved = None;
                }
                output.post(Event::Changed(result.map_err(|e| format!("{e:#}"))));
            }
            Ok(Command::Startup(mode, enabled)) => {
                let result = startup::set(mode, enabled);
                view.startup = startup_status();
                output.post(Event::Changed(result.map_err(|e| format!("{e:#}"))));
            }
        }
    }
}
