#[path = "sign_in.rs"]
mod sign_in;
#[path = "watch.rs"]
mod watch;

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local};
use rusty_tomorrow_engine::{
    project::{self, Report, Task},
    reminders::{
        Action, Book, Change, Choice, DEFAULT_REVIEW_DAYS, Discovery, Kind, Live, Reminder, Scan,
        ScanEffect, State, Store, Trigger,
    },
    windows_state,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub struct Engine {
    watch: Option<watch::Watch>,
}

type ActiveScan = (Arc<Scan>, JoinHandle<Result<Report, String>>);
type Reader = fn(Kind, &mut HashMap<String, String>) -> Result<Vec<Choice>>;

struct Session {
    _lock: File,
    dir: PathBuf,
    read: Reader,
    store: Store,
    book: Book,
    live: Live,
    checked: BTreeMap<Kind, i64>,
    queued: VecDeque<Weak<Scan>>,
    scanning: Option<ActiveScan>,
    warning: Option<String>,
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .with_context(|| format!("Missing {field}"))
}

fn kind(value: &Value) -> Result<Kind> {
    Kind::ALL
        .into_iter()
        .find(|kind| value == kind.title())
        .context("Choose a reminder type")
}

fn stamp(rule: &Reminder) -> Value {
    json!([rule.message, rule.trigger])
}

fn action_stamp(rule: &Reminder) -> Value {
    json!([
        rule.message,
        rule.trigger,
        rule.state,
        rule.last_event,
        rule.last_verified
    ])
}

fn folder_input(request: &Value) -> Result<Value> {
    let paths: Vec<PathBuf> = serde_json::from_value(request["paths"].clone())?;
    let [path] = paths.as_slice() else {
        bail!("Select exactly one local folder.");
    };
    ensure!(
        crate::store::local(path) && project::valid_root(path),
        "Select a local subfolder, not a disk root, link or network path."
    );
    project::check_root(path)?;
    let folder = Trigger::from_input(
        Kind::Folder,
        path.to_str().context("Unsupported folder path.")?,
        None,
    )?;
    Ok(json!({"path": folder.input()}))
}

fn save_change(request: &Value, id: Option<u64>) -> Result<Change> {
    let kind = kind(&request["kind"])?;
    let input = text(request, "target")?;
    let choice = &request["selected"];
    let selected = if choice.is_null() {
        None
    } else {
        Some(Choice {
            key: text(choice, "key")?.into(),
            name: text(choice, "name")?.into(),
        })
    };
    if kind == Kind::Project {
        ensure!(
            request["consent"].as_str() == Some(input),
            "Allow read-only Markdown scans for this specific folder before saving."
        );
    }
    let mut trigger = Trigger::from_input(kind, input, selected.as_ref())?;
    if let Trigger::Backup { days, .. } = &mut trigger {
        *days = serde_json::from_value(request["days"].clone())
            .context("Enter a review interval of 1–365 whole days")?;
    }
    Ok(Change::Save {
        id,
        message: text(request, "message")?.into(),
        trigger,
    })
}

fn action(request: &Value) -> Result<Action> {
    match text(request, "action")? {
        "snooze" => Ok(Action::Snooze(serde_json::from_value(
            request["minutes"].clone(),
        )?)),
        "dismiss" => Ok(Action::Dismiss),
        "rearm" => Ok(Action::Rearm),
        "recheck" => Ok(Action::Recheck),
        "verify" if request["confirmed"] == true => Ok(Action::Verify),
        "delete" if request["confirmed"] == true => Ok(Action::Delete),
        _ => bail!("Choose and confirm a reminder action."),
    }
}

fn when(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .map(|date| {
            date.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown date".into())
}

fn choice(item: &Choice) -> Value {
    json!({"name": item.name, "key": item.key})
}

fn task_info(root: &str, task: &Task) -> Value {
    json!({
        "text": task.text, "file": task.file, "line": task.line,
        "path": Path::new(root).join(&task.file)
    })
}

fn open_source(rule: &Reminder, request: &Value) -> Result<()> {
    ensure!(request["confirmed"] == true, "Confirm opening the note.");
    let (Trigger::Project { path }, Discovery::Ready(report), State::Alert) =
        (&rule.trigger, &rule.discovery, rule.state)
    else {
        bail!("Recheck tasks before opening this note.")
    };
    let task = report
        .tasks
        .iter()
        .find(|task| task_info(path, task) == request["task"])
        .context("The task has changed. Recheck this project.")?;
    project::open_source(Path::new(path), task)
}

fn describe(id: u64, rule: &Reminder, live: &Live, now: i64) -> Value {
    let target = &rule.trigger;
    let (state, status) = match rule.state {
        State::Armed if rule.discovery.pending() => ("armed", "Checking notes…".into()),
        State::Armed if matches!(rule.discovery, Discovery::Failed(_)) => {
            ("armed", "Scan failed".into())
        }
        State::Armed if target.kind() == Kind::Backup && rule.due(now) => {
            ("armed", "Review due on return".into())
        }
        State::Armed if rule.previous == Some(true) => ("armed", "Waiting for return".into()),
        State::Armed => ("armed", "Armed".into()),
        State::Dismissed => ("dismissed", "Dismissed".into()),
        State::Alert => ("alert", "Alert".into()),
        State::Snoozed(_) if rule.discovery.pending() => ("snoozed", "Checking notes…".into()),
        State::Snoozed(at) if at <= now && target.kind().review() => {
            ("snoozed", "Snooze ended · Waiting for return".into())
        }
        State::Snoozed(at) => ("snoozed", format!("Snoozed until {}", when(at))),
    };
    let mut tasks = Vec::new();
    let mut interval = DEFAULT_REVIEW_DAYS;
    let detail = match target {
        Trigger::Backup { days, .. } => {
            interval = *days;
            let review = match (rule.last_verified, rule.due_at()) {
                (Some(last), Some(next)) => format!(
                    "Verified {} · {} {}",
                    when(last),
                    if rule.due(now) {
                        "Due since"
                    } else {
                        "Next due"
                    },
                    when(next)
                ),
                _ => "Never verified · First review due on return".into(),
            };
            format!("{review} · Every {days} days")
        }
        Trigger::Project { path } => match &rule.discovery {
            Discovery::Idle => "Read-only Markdown review".into(),
            Discovery::Queued(_) | Discovery::Scanning(_) => "Looking for unfinished tasks…".into(),
            Discovery::Failed(error) => format!("Scan failed: {error}"),
            Discovery::Ready(report) => {
                if rule.state == State::Alert {
                    tasks.extend(report.tasks.iter().map(|task| task_info(path, task)));
                }
                let mut detail = format!(
                    "{} unfinished · {} notes · {} skipped{}",
                    report.tasks.len(),
                    report.notes,
                    report.skipped,
                    if report.limited {
                        " · Scan limit reached"
                    } else {
                        ""
                    }
                );
                if rule.state == State::Alert
                    && report.tasks.is_empty()
                    && (report.skipped > 0 || report.limited)
                {
                    detail.push_str(". Incomplete scan: alert retained. Recheck after making the remaining notes available.");
                }
                detail
            }
        },
        _ => String::new(),
    };
    let current = match target.present(live) {
        Some(true) => target
            .connected_drive(live)
            .map_or("Present now", |drive| &drive.name),
        Some(false) => "Not present",
        None if rule.watching() => "Waiting for a successful check",
        None => "Not monitoring",
    };
    json!({
        "id": id, "stamp": stamp(rule), "action_stamp": action_stamp(rule), "message": rule.message, "kind": target.kind().title(),
        "condition": target.kind().condition(), "target": target.input(), "name": target.name(),
        "selected": target.selection().as_ref().map(choice), "days": interval,
        "state": state, "status": status, "current": current, "detail": detail, "tasks": tasks,
        "can_verify": rule.state != State::Dismissed && target.connected_drive(live).is_some(),
        "can_recheck": rule.can_recheck(live), "event": rule.last_event.map(when),
        "event_at": rule.last_event, "scanning": rule.discovery.pending()
    })
}

impl Session {
    fn open(dir: &Path, read: Reader) -> Result<Self> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(dir.join("watch.lock"))
            .context("Close any other Tomorrow preview first")?;
        let (store, book) = Store::open(dir).context(
            "Cannot load reminders. Nothing was overwritten. Check the Tomorrow data and restart.",
        )?;
        Ok(Self {
            _lock: lock,
            dir: dir.to_path_buf(),
            read,
            store,
            book,
            live: Live::new(),
            checked: BTreeMap::new(),
            queued: VecDeque::new(),
            scanning: None,
            warning: None,
        })
    }

    fn reload(&mut self, request: &Value) -> Result<()> {
        ensure!(
            request["confirmed"] == true,
            "Confirm reloading saved reminders."
        );
        let (store, book) = Store::open(&self.dir)
            .context("Could not reload both reminder files. Your current reminders were kept.")?;
        self.store = store;
        self.book = book;
        self.live.clear();
        self.checked.clear();
        self.queued.clear();
        self.warning = None;
        Ok(())
    }

    fn observe(&mut self, now: i64) -> bool {
        let mut effect = ScanEffect::Quiet;
        if self
            .scanning
            .as_ref()
            .is_some_and(|(_, handle)| handle.is_finished())
            && let Some((job, handle)) = self.scanning.take()
        {
            let result = handle
                .join()
                .unwrap_or_else(|_| Err("Task scan interrupted".into()));
            effect = self.book.finish_scan(&job, result, &self.live);
        }
        let alert = self.book.observe(&self.live, now) || effect == ScanEffect::Alert;
        for job in self.book.take_scans() {
            self.queued.push_back(Arc::downgrade(&job));
        }
        // One bounded scan at a time. Dropped or retargeted reminders cancel queued work.
        while self.scanning.is_none()
            && let Some(next) = self.queued.pop_front()
        {
            if let Some(job) = next.upgrade() {
                let path = job.path.clone();
                self.scanning = Some((
                    job,
                    thread::spawn(move || {
                        project::scan(Path::new(&path)).map_err(|error| format!("{error:#}"))
                    }),
                ));
            }
        }
        if alert || effect == ScanEffect::Save {
            self.warning = self
                .store
                .save(&self.book)
                .err()
                .map(|error| format!("Alert changes not saved: {error:#}"));
        }
        alert
    }

    fn mutate(&mut self, request: &Value, now: i64) -> Result<()> {
        let id: Option<u64> = serde_json::from_value(request["id"].clone())?;
        if let Some(id) = id {
            let rule = self
                .book
                .rules
                .get(&id)
                .context("Reminder no longer exists.")?;
            let expected = if request["op"] == "save" {
                stamp(rule)
            } else {
                action_stamp(rule)
            };
            ensure!(
                expected == request["stamp"],
                "The reminder changed. Review its latest state first."
            );
        }
        let change = match text(request, "op")? {
            "save" => save_change(request, id)?,
            "apply" => Change::Apply(id.context("Select a reminder.")?, action(request)?),
            "source" => {
                return open_source(
                    &self.book.rules[&id.context("Select a reminder.")?],
                    request,
                );
            }
            "retry" => {
                self.store.save(&self.book)?;
                self.warning = None;
                return Ok(());
            }
            _ => bail!("Unknown reminder command."),
        };
        if matches!(
            change,
            Change::Apply(_, Action::Verify)
                | Change::Save {
                    trigger: Trigger::Backup { .. },
                    ..
                }
        ) {
            // Verification must use the actual volume at confirmation time, not a cached letter.
            let current = (self.read)(Kind::Backup, &mut HashMap::new())
                .map_err(|error| format!("{error:#}"));
            self.live.insert(Kind::Backup, current);
            self.checked.insert(Kind::Backup, now);
        }
        let mut next = self.book.clone();
        next.apply(change, &self.live, now)?;
        self.store.save(&next)?;
        self.book = next;
        self.warning = None;
        Ok(())
    }

    fn snapshot(&self, inspect: Option<Kind>, now: i64, alert: bool) -> Value {
        let rules: Vec<_> = self
            .book
            .rules
            .iter()
            .map(|(&id, rule)| describe(id, rule, &self.live, now))
            .collect();
        let errors: Vec<_> = self
            .live
            .iter()
            .filter_map(|(kind, result)| {
                result
                    .as_ref()
                    .err()
                    .map(|error| format!("{}: {error}", kind.title()))
            })
            .collect();
        let source = inspect.map(Kind::source);
        let reading = source.and_then(|kind| self.live.get(&kind));
        let choices: Vec<_> = reading
            .and_then(|result| result.as_ref().ok())
            .into_iter()
            .flatten()
            .filter(|item| {
                inspect != Some(Kind::Project) || project::valid_root(Path::new(&item.key))
            })
            .map(choice)
            .collect();
        json!({
            "rules": rules, "alert": alert, "warning": self.warning,
            "errors": errors.join("\n"), "inspect": inspect.map(Kind::title),
            "source_checked": source.and_then(|kind| self.checked.get(&kind)),
            "source_ready": reading.is_some_and(Result::is_ok),
            "choices": choices, "checked": now
        })
    }
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        match text(request, "op")? {
            "folder" => return folder_input(request),
            "sign_in_status" | "set_sign_in" => return sign_in::handle(request),
            "profile" => return Ok(json!({"path": crate::data_dir()?})),
            "poll" | "reload" | "save" | "apply" | "source" | "retry" => {}
            _ => bail!("Unknown reminder command."),
        }
        if self.watch.is_none() {
            let session = Session::open(&crate::data_dir()?, windows_state::sample)?;
            self.watch = Some(watch::Watch::start(session)?);
        }
        self.watch
            .as_ref()
            .context("No reminder book.")?
            .handle(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_sources(_: Kind, _: &mut HashMap<String, String>) -> Result<Vec<Choice>> {
        panic!("Unexpected Windows source check")
    }

    #[test]
    fn profile_rule_surfaces_after_return_and_snoozes_across_restart() -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("watch-")
            .tempdir_in(std::env::current_dir()?)?;
        let mut session = Session::open(dir.path(), no_sources)?;
        session.mutate(
            &json!({"op":"save", "kind":"Network", "target":"Office",
            "message":"Review plan", "selected":{"name":"Office","key":"one"}}),
            1,
        )?;
        session.live.insert(
            Kind::Network,
            Ok(vec![Choice {
                key: "two".into(),
                name: "Office".into(),
            }]),
        );
        assert!(!session.observe(2));
        session.live.insert(
            Kind::Network,
            Ok(vec![Choice {
                key: "one".into(),
                name: "New name".into(),
            }]),
        );
        assert!(session.observe(3));
        let row = &session.snapshot(None, 3, true)["rules"][0];
        assert_eq!(row["state"], "alert");
        drop(session);
        let mut session = Session::open(dir.path(), no_sources)?;
        let restored = session.snapshot(None, 4, false);
        assert_eq!(restored["rules"][0]["state"], "alert");
        assert_eq!(restored["alert"], false);
        session.mutate(
            &json!({"op":"apply","id":1,"stamp":row["action_stamp"],"action":"snooze","minutes":10}),
            4,
        )?;
        assert!(session.mutate(
            &json!({"op":"apply","id":1,"stamp":row["action_stamp"],"action":"delete","confirmed":true}),
            5,
        ).is_err());
        drop(session);
        let mut session = Session::open(dir.path(), no_sources)?;
        assert!(!session.observe(603));
        assert!(session.observe(604));
        assert!(!session.observe(605));
        Ok(())
    }

    #[test]
    fn folder_handoff_validates_the_whole_selection_without_creating_a_reminder() -> Result<()> {
        let mut engine = Engine::default();
        for paths in [
            json!([]),
            json!([r"C:\one", r"C:\two"]),
            json!([r"\\server\share"]),
            json!([r"C:\"]),
            json!([r"relative"]),
            json!([r"C:\one\..\other"]),
        ] {
            assert!(
                engine
                    .handle(&json!({"op":"folder", "paths":paths}))
                    .is_err()
            );
        }
        let dir = tempfile::Builder::new()
            .prefix("synthetic-")
            .tempdir_in(std::env::current_dir()?)?;
        let accepted = engine.handle(&json!({"op":"folder","paths":[dir.path()]}))?;
        assert_eq!(accepted["path"], json!(dir.path()));
        assert!(engine.watch.is_none());
        Ok(())
    }

    #[test]
    fn reload_recovers_the_saved_book_only_after_both_files_validate() -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("reload-")
            .tempdir_in(std::env::current_dir()?)?;
        let mut session = Session::open(dir.path(), no_sources)?;
        session.mutate(
            &json!({"op":"save","kind":"Network","target":"Studio","message":"Check plans"}),
            1,
        )?;
        session.warning = Some("Save failed".into());
        session.book.rules.get_mut(&1).unwrap().message = "Unsaved".into();
        assert!(session.reload(&json!({})).is_err());
        let malformed = dir.path().join("reviews.json");
        std::fs::write(&malformed, "invalid")?;
        let request = json!({"op":"reload","confirmed":true});
        assert!(session.reload(&request).is_err());
        assert_eq!(session.book.rules[&1].message, "Unsaved");
        assert!(session.warning.is_some());
        assert_eq!(std::fs::read_to_string(&malformed)?, "invalid");
        std::fs::remove_file(malformed)?;
        session.reload(&request)?;
        assert_eq!(session.book.rules[&1].message, "Check plans");
        assert!(session.warning.is_none());
        Ok(())
    }

    #[test]
    fn backup_verification_rechecks_the_volume_after_confirmation() -> Result<()> {
        const EXPECTED: &str = "ab676f48-a03e-4577-af45-38ee1b9b087d";
        const REPLACEMENT_VOLUME: &str = "18d4d7e1-c19b-4127-b0c7-8bc303a961ac";
        let dir = tempfile::Builder::new()
            .prefix("verification-")
            .tempdir_in(std::env::current_dir()?)?;
        let mut session = Session::open(dir.path(), |kind, _| {
            assert_eq!(kind, Kind::Backup);
            Ok(vec![Choice {
                key: EXPECTED.into(),
                name: "E: USB".into(),
            }])
        })?;
        session.mutate(
            &json!({
                "op":"save", "kind":"Backup drive", "target": EXPECTED,
                "selected":{"key":EXPECTED,"name":"E: USB"}, "days":14, "message":"Confirm restore"
            }),
            2,
        )?;
        let mut check = json!({
            "op":"apply", "id":1, "action":"verify", "stamp":action_stamp(&session.book.rules[&1])
        });
        session.read = no_sources;
        assert!(session.mutate(&check, 3).is_err());
        check["confirmed"] = json!(true);
        session.read = |_, _| {
            Ok(vec![Choice {
                key: REPLACEMENT_VOLUME.into(),
                name: "E: USB".into(),
            }])
        };
        assert!(session.mutate(&check, 4).is_err());
        assert!(session.book.rules[&1].last_verified.is_none());
        session.read = |_, _| {
            Ok(vec![Choice {
                key: EXPECTED.into(),
                name: "G: USB".into(),
            }])
        };
        session.mutate(&check, 5)?;
        assert_eq!(session.book.rules[&1].last_verified, Some(5));
        Ok(())
    }

    #[test]
    fn partial_scan_does_not_look_like_a_completed_project() {
        let rule = Reminder {
            message: "Review tasks".into(),
            trigger: Trigger::Project {
                path: r"C:\Example".into(),
            },
            state: State::Alert,
            last_event: Some(1),
            last_verified: None,
            previous: Some(true),
            discovery: Discovery::Ready(Arc::new(Report {
                skipped: 2,
                ..Report::default()
            })),
        };
        let details = describe(1, &rule, &Live::new(), 10);
        assert!(
            details["detail"]
                .as_str()
                .unwrap()
                .contains("alert retained")
        );
        assert_eq!(details["can_recheck"], true);
    }

    #[test]
    fn reusing_consent_for_a_different_project_or_deleting_without_confirmation_fails() {
        let mut draft = json!({"kind":"Markdown tasks", "target":r"C:\synthetic\new",
            "consent":r"C:\synthetic\old","message":"Check tasks"});
        assert!(save_change(&draft, None).is_err());
        draft["consent"] = draft["target"].clone();
        assert!(save_change(&draft, None).is_ok());
        assert!(action(&json!({"action":"delete"})).is_err());
    }
}
