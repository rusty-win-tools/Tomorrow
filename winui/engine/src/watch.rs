use super::{Choice, Kind, Reader, Session, State, kind, windows_state};
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, btree_map::Entry},
    sync::{
        Arc, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

enum Event {
    Request(Value, Sender<Result<Value>>),
    Reading(Kind, Weak<()>, Result<Vec<Choice>, String>),
    Stop,
}

struct Source {
    _active: Arc<()>,
    refresh: SyncSender<()>,
}

impl Source {
    fn start(kind: Kind, read: Reader, events: SyncSender<Event>) -> Result<Self> {
        let active = Arc::new(());
        let token = Arc::downgrade(&active);
        let (refresh, requests) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name(format!("Tomorrow · {}", kind.title()))
            .spawn(move || {
                let mut labels = HashMap::new();
                while token.strong_count() > 0 {
                    let result = read(kind, &mut labels).map_err(|error| format!("{error:#}"));
                    if events
                        .send(Event::Reading(kind, token.clone(), result))
                        .is_err()
                        || matches!(
                            requests.recv_timeout(Duration::from_secs(2)),
                            Err(RecvTimeoutError::Disconnected)
                        )
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            _active: active,
            refresh,
        })
    }
}

struct Monitor {
    session: Session,
    events: SyncSender<Event>,
    sources: BTreeMap<Kind, Source>,
    inspecting: Option<Kind>,
    window: Option<isize>,
    alerted: bool,
}

impl Monitor {
    fn new(session: Session, events: SyncSender<Event>) -> Self {
        Self {
            session,
            events,
            sources: BTreeMap::new(),
            inspecting: None,
            window: None,
            alerted: false,
        }
    }

    fn sync_sources(&mut self, refresh: bool) {
        let wanted: BTreeSet<_> = self
            .session
            .book
            .rules
            .values()
            .filter(|rule| rule.watching())
            .map(|rule| rule.trigger.kind().source())
            .chain(self.inspecting.map(Kind::source))
            .collect();
        self.sources.retain(|kind, _| wanted.contains(kind));
        self.session.live.retain(|kind, _| wanted.contains(kind));
        self.session.checked.retain(|kind, _| wanted.contains(kind));
        for source in wanted {
            match self.sources.entry(source) {
                Entry::Vacant(entry) => {
                    match Source::start(source, self.session.read, self.events.clone()) {
                        Ok(watch) => {
                            entry.insert(watch);
                        }
                        Err(error) => {
                            self.session
                                .live
                                .insert(source, Err(format!("Check unavailable: {error}")));
                        }
                    }
                }
                Entry::Occupied(entry) if refresh => {
                    let _ = entry.get().refresh.try_send(());
                }
                _ => {}
            }
        }
    }

    fn update(&mut self, refresh: bool) {
        if self.session.observe(Utc::now().timestamp()) {
            self.alerted = true;
            if let Some(window) = self.window {
                windows_state::notify(window);
            }
        }
        self.sync_sources(refresh);
    }

    fn request(&mut self, input: &Value) -> Result<Value> {
        let now = Utc::now().timestamp();
        if input["op"] == "poll" {
            self.inspecting = (!input["inspect"].is_null())
                .then(|| kind(&input["inspect"]))
                .transpose()?;
            self.window = input["window"]
                .as_i64()
                .filter(|hwnd| *hwnd != 0)
                .map(|hwnd| hwnd as isize);
        } else if input["op"] == "reload" {
            self.session.reload(input)?;
            self.sources.clear();
            self.alerted = false;
        } else {
            // Ignore any drive reading in flight before the fresh confirmation check.
            if input["action"] == "verify" || input["kind"] == Kind::Backup.title() {
                self.sources.remove(&Kind::Backup);
            }
            if let Err(error) = self.session.mutate(input, now) {
                self.sync_sources(false);
                return Err(error);
            }
        }
        self.update(input["refresh"] == true);
        let alert = std::mem::take(&mut self.alerted)
            && self
                .session
                .book
                .rules
                .values()
                .any(|rule| rule.state == State::Alert);
        let mut response = self.session.snapshot(self.inspecting, now, alert);
        if input["op"] == "save" {
            response["saved"] = json!(
                input["id"].as_u64().or_else(|| self
                    .session
                    .book
                    .rules
                    .keys()
                    .next_back()
                    .copied())
            );
        }
        Ok(response)
    }

    fn accept(&mut self, source: Kind, token: Weak<()>, value: Result<Vec<Choice>, String>) {
        // An old check can return after switching views or reloading the profile.
        if token.upgrade().is_none() {
            return;
        }
        self.session.live.insert(source, value);
        self.session.checked.insert(source, Utc::now().timestamp());
        self.update(false);
    }

    fn run(mut self, inbox: Receiver<Event>) {
        loop {
            match inbox.recv_timeout(Duration::from_secs(1)) {
                Ok(Event::Request(request, reply)) => {
                    if reply.send(self.request(&request)).is_err() {
                        break;
                    }
                }
                Ok(Event::Reading(source, token, value)) => {
                    self.accept(source, token, value);
                }
                Err(RecvTimeoutError::Timeout) => self.update(false),
                Err(RecvTimeoutError::Disconnected) | Ok(Event::Stop) => break,
            }
        }
    }
}

pub(super) struct Watch {
    events: SyncSender<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Watch {
    pub(super) fn start(session: Session) -> Result<Self> {
        let (events, inbox) = mpsc::sync_channel(16);
        let monitor = Monitor::new(session, events.clone());
        let worker = thread::Builder::new()
            .name("Tomorrow reminders".into())
            .spawn(move || monitor.run(inbox))?;
        Ok(Self {
            events,
            worker: Some(worker),
        })
    }

    pub(super) fn handle(&self, request: &Value) -> Result<Value> {
        let (reply, result) = mpsc::channel();
        self.events
            .send(Event::Request(request.clone(), reply))
            .map_err(|_| anyhow::anyhow!("Reminder worker stopped. Restart Tomorrow."))?;
        result
            .recv()
            .context("Reminder worker stopped before replying.")?
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(kind: Kind, history: &mut HashMap<String, String>) -> Result<Vec<Choice>> {
        assert_eq!(kind, Kind::Network);
        if history.insert("seen".into(), "once".into()).is_none() {
            Ok(Vec::new())
        } else if history
            .insert("unavailable".into(), "once".into())
            .is_none()
        {
            anyhow::bail!("Synthetic source unavailable")
        } else {
            Ok(vec![Choice {
                key: "one".into(),
                name: "Studio".into(),
            }])
        }
    }

    #[test]
    fn observations_are_scoped_and_arrivals_do_not_depend_on_polling() -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("sensors-")
            .tempdir_in(std::env::current_dir()?)?;
        let (events, inbox) = mpsc::sync_channel(16);
        let mut monitor = Monitor::new(Session::open(dir.path(), samples)?, events);
        let poll = json!({"op":"poll"});
        let refresh = json!({"op":"poll","refresh":true});
        let next = || -> Result<_> {
            let Event::Reading(source, token, value) =
                inbox.recv_timeout(Duration::from_secs(8))?
            else {
                anyhow::bail!("Expected a source check.")
            };
            Ok((source, token, value))
        };
        monitor.request(&poll)?;
        assert!(monitor.sources.is_empty());
        monitor.request(&json!({"op":"poll","inspect":"Network"}))?;
        let (source, token, value) = next()?;
        monitor.request(&poll)?;
        monitor.accept(source, token, value);
        assert!(monitor.session.live.is_empty());
        monitor
            .request(&json!({"op":"save","kind":"Network","target":"Studio","message":"Review"}))?;
        for step in 0..3 {
            if step > 0 {
                monitor.request(&refresh)?;
            }
            let (source, token, value) = next()?;
            monitor.accept(source, token, value);
            if step < 2 {
                assert!(!monitor.alerted);
            }
        }
        assert_eq!(monitor.session.book.rules[&1].state, State::Alert);
        assert!(monitor.sources.is_empty());
        assert_eq!(monitor.request(&poll)?["alert"], true);
        assert_eq!(monitor.request(&poll)?["alert"], false);
        Ok(())
    }
}
