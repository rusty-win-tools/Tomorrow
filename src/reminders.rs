use crate::project::{self, Report};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Device,
    Folder,
    Network,
    Backup,
    Project,
}

impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Device,
        Self::Folder,
        Self::Network,
        Self::Backup,
        Self::Project,
    ];

    pub fn source(self) -> Self {
        if self == Self::Project {
            Self::Folder
        } else {
            self
        }
    }

    pub fn review(self) -> bool {
        matches!(self, Self::Backup | Self::Project)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Device => "Device",
            Self::Folder => "Folder",
            Self::Network => "Network",
            Self::Backup => "Backup drive",
            Self::Project => "Markdown tasks",
        }
    }

    pub fn condition(self) -> &'static str {
        match self {
            Self::Device => "Device connects",
            Self::Folder => "Folder opens in Explorer",
            Self::Network => "Network connects",
            Self::Backup => "Backup drive returns and review is due",
            Self::Project => "Project reopens with unfinished tasks",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub key: String,
    pub name: String,
}

pub type Live = BTreeMap<Kind, Result<Vec<Choice>, String>>;

pub const DEFAULT_REVIEW_DAYS: u16 = 30;

pub fn volume_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    Device {
        instance: String,
        name: String,
    },
    Folder {
        path: String,
    },
    Network {
        profile: Option<String>,
        name: String,
    },
    Backup {
        volume: String,
        name: String,
        days: u16,
    },
    Project {
        path: String,
    },
}

pub fn folder_path(input: &str) -> Option<String> {
    let path = Path::new(input);
    if !path.is_absolute() || input.contains('\0') {
        return None;
    }
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        || parts.any(|p| matches!(p, Component::ParentDir))
    {
        return None;
    }
    let clean: PathBuf = path.components().collect();
    Some(clean.to_str()?.into())
}

impl Trigger {
    pub fn from_input(kind: Kind, input: &str, selected: Option<&Choice>) -> Result<Self> {
        let input = input.trim();
        ensure!(
            !input.is_empty() && !input.contains('\0'),
            "Choose or enter a target"
        );
        match kind {
            Kind::Device => {
                ensure!(
                    input.split('\\').count() >= 3
                        && input.split('\\').all(|s| !s.is_empty())
                        && !input.contains(['*', '?']),
                    "Choose a device or enter the full Windows device instance ID"
                );
                let name = selected
                    .filter(|c| c.key.eq_ignore_ascii_case(input))
                    .map_or(input, |c| c.name.as_str());
                Ok(Self::Device {
                    instance: input.into(),
                    name: name.into(),
                })
            }
            Kind::Folder | Kind::Project => {
                let path =
                    folder_path(input).context("Choose an absolute folder path without ..")?;
                if kind == Kind::Project {
                    ensure!(
                        project::valid_root(Path::new(&path)),
                        "Choose a local project folder, not a disk root or network share"
                    );
                    Ok(Self::Project { path })
                } else {
                    Ok(Self::Folder { path })
                }
            }
            Kind::Network => {
                let profile = selected.filter(|c| c.name == input).map(|c| c.key.clone());
                Ok(Self::Network {
                    profile,
                    name: input.into(),
                })
            }
            Kind::Backup => {
                let choice = selected
                    .filter(|c| {
                        c.key.eq_ignore_ascii_case(input)
                            && volume_id(input)
                            && !c.name.trim().is_empty()
                    })
                    .context("Select an external volume from the live drive list")?;
                Ok(Self::Backup {
                    volume: choice.key.clone(),
                    name: choice.name.clone(),
                    days: DEFAULT_REVIEW_DAYS,
                })
            }
        }
    }

    fn validate(&self) -> Result<()> {
        let mut validated = Self::from_input(self.kind(), self.input(), self.selection().as_ref())?;
        if let Self::Backup { days, .. } = self {
            ensure!(
                (1..=365).contains(days),
                "Choose an interval of 1 to 365 days"
            );
            if let Self::Backup { days: value, .. } = &mut validated {
                *value = *days;
            }
        }
        ensure!(&validated == self, "Invalid reminder target");
        Ok(())
    }

    fn same_target(&self, other: &Self) -> bool {
        if self.kind().review() {
            self.kind() == other.kind()
                && self.input().to_lowercase() == other.input().to_lowercase()
        } else {
            self == other
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Device { .. } => Kind::Device,
            Self::Folder { .. } => Kind::Folder,
            Self::Network { .. } => Kind::Network,
            Self::Backup { .. } => Kind::Backup,
            Self::Project { .. } => Kind::Project,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Folder { path } | Self::Project { path } => path,
            Self::Device { name, .. } | Self::Network { name, .. } | Self::Backup { name, .. } => {
                name
            }
        }
    }

    pub fn input(&self) -> &str {
        match self {
            Self::Device { instance, .. } => instance,
            Self::Backup { volume, .. } => volume,
            _ => self.name(),
        }
    }

    pub fn selection(&self) -> Option<Choice> {
        let key = match self {
            Self::Device { instance, .. } => instance,
            Self::Backup { volume, .. } => volume,
            Self::Network {
                profile: Some(profile),
                ..
            } => profile,
            _ => return None,
        };
        Some(Choice {
            key: key.clone(),
            name: self.name().into(),
        })
    }

    pub fn present(&self, live: &Live) -> Option<bool> {
        let choices = live.get(&self.kind().source())?.as_ref().ok()?;
        Some(choices.iter().any(|v| match self {
            Self::Device { instance, .. } => v.key.eq_ignore_ascii_case(instance),
            Self::Backup { volume, .. } => v.key.eq_ignore_ascii_case(volume),
            Self::Network {
                profile: Some(id), ..
            } => v.key.eq_ignore_ascii_case(id),
            Self::Network {
                profile: None,
                name,
            } => v.name.to_lowercase() == name.to_lowercase(),
            Self::Folder { path } | Self::Project { path } => {
                v.key.to_lowercase() == path.to_lowercase()
            }
        }))
    }

    pub fn connected_drive<'a>(&self, live: &'a Live) -> Option<&'a Choice> {
        let Self::Backup { volume, .. } = self else {
            return None;
        };
        live.get(&Kind::Backup)?
            .as_ref()
            .ok()?
            .iter()
            .find(|v| v.key.eq_ignore_ascii_case(volume))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Armed,
    Alert,
    Snoozed(i64),
    Dismissed,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Scan {
    pub id: u64,
    pub path: String,
    at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Discovery {
    #[default]
    Idle,
    Queued(i64),
    Scanning(Arc<Scan>),
    Ready(Arc<Report>),
    Failed(String),
}

impl Discovery {
    pub fn pending(&self) -> bool {
        matches!(self, Self::Queued(_) | Self::Scanning(_))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScanEffect {
    Quiet,
    Save,
    Alert,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    pub message: String,
    pub trigger: Trigger,
    pub state: State,
    pub last_event: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified: Option<i64>,
    // Task text and source locations must never enter the on-disk reminder book.
    #[serde(skip)]
    pub discovery: Discovery,
    // The first successful observation after launch establishes a baseline, not an arrival.
    #[serde(skip)]
    pub previous: Option<bool>,
}

impl Reminder {
    pub fn due_at(&self) -> Option<i64> {
        let Trigger::Backup { days, .. } = self.trigger else {
            return None;
        };
        Some(self.last_verified?.saturating_add(i64::from(days) * 86_400))
    }

    pub fn due(&self, now: i64) -> bool {
        self.due_at().is_none_or(|at| now >= at)
    }

    pub fn watching(&self) -> bool {
        self.state == State::Armed
            || (self.trigger.kind().review() && self.state != State::Dismissed)
    }

    pub fn can_recheck(&self, live: &Live) -> bool {
        self.trigger.kind() == Kind::Project
            && !self.discovery.pending()
            && (self.state == State::Alert
                || (self.state == State::Armed
                    && matches!(self.discovery, Discovery::Failed(_))
                    && self.trigger.present(live) == Some(true)))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Snooze(u32),
    Verify,
    Recheck,
    Dismiss,
    Rearm,
    Delete,
}

#[derive(Debug, Clone)]
pub enum Change {
    Save {
        id: Option<u64>,
        message: String,
        trigger: Trigger,
    },
    Apply(u64, Action),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    version: u32,
    next: u64,
    pub rules: BTreeMap<u64, Reminder>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            version: 1,
            next: 1,
            rules: BTreeMap::new(),
        }
    }
}

impl Book {
    pub fn observe(&mut self, live: &Live, now: i64) -> bool {
        let mut alert = false;
        for rule in self.rules.values_mut() {
            if rule.discovery.pending() {
                continue;
            }
            match rule.state {
                State::Armed => {
                    let Some(present) = rule.trigger.present(live) else {
                        continue;
                    };
                    if rule.previous.replace(present) != Some(false) || !present || !rule.due(now) {
                        continue;
                    }
                }
                State::Snoozed(until) if now >= until => {
                    if rule.trigger.kind().review() && rule.trigger.present(live) != Some(true) {
                        continue;
                    }
                }
                State::Alert
                    if rule.trigger.kind() == Kind::Project
                        && rule.discovery == Discovery::Idle => {}
                _ => continue,
            }
            if rule.trigger.kind() == Kind::Project {
                rule.discovery = Discovery::Queued(now);
                continue;
            }
            if rule.state == State::Armed {
                rule.last_event = Some(now);
            }
            rule.state = State::Alert;
            alert = true;
        }
        alert
    }

    pub fn take_scans(&mut self) -> Vec<Arc<Scan>> {
        let mut jobs = Vec::new();
        for (&id, rule) in &mut self.rules {
            if let Discovery::Queued(at) = rule.discovery
                && let Trigger::Project { path } = &rule.trigger
            {
                let job = Arc::new(Scan {
                    id,
                    path: path.clone(),
                    at,
                });
                rule.discovery = Discovery::Scanning(job.clone());
                jobs.push(job);
            }
        }
        jobs
    }

    pub fn finish_scan(
        &mut self,
        job: &Arc<Scan>,
        result: Result<Report, String>,
        live: &Live,
    ) -> ScanEffect {
        let Some(rule) = self.rules.get_mut(&job.id) else {
            return ScanEffect::Quiet;
        };
        // A completed job may belong to a deleted, retargeted, snoozed or paused rule.
        if !matches!(&rule.discovery, Discovery::Scanning(active) if Arc::ptr_eq(active, job)) {
            return ScanEffect::Quiet;
        }
        let tasks = result.as_ref().is_ok_and(|report| !report.tasks.is_empty());
        rule.discovery = match result {
            Ok(report) => Discovery::Ready(Arc::new(report)),
            Err(error) => Discovery::Failed(error),
        };
        if tasks {
            if rule.state == State::Alert {
                return ScanEffect::Quiet;
            }
            if rule.state == State::Armed {
                rule.last_event = Some(job.at);
            }
            rule.state = State::Alert;
            return ScanEffect::Alert;
        }
        if rule.state == State::Alert
            && !matches!(&rule.discovery, Discovery::Ready(report) if !report.limited && report.skipped == 0)
        {
            // A failed/partial rescan cannot establish that every task was completed.
            return ScanEffect::Quiet;
        }
        rule.previous = rule.trigger.present(live).or(rule.previous);
        if rule.state != State::Armed {
            rule.state = State::Armed;
            return ScanEffect::Save;
        }
        ScanEffect::Quiet
    }

    pub fn apply(&mut self, change: Change, live: &Live, now: i64) -> Result<()> {
        match change {
            Change::Save {
                id,
                message,
                trigger,
            } => {
                let message = message.trim().to_owned();
                ensure!(
                    !message.is_empty() && message.chars().count() <= 500,
                    "Enter a reminder (up to 500 characters)"
                );
                trigger.validate()?;
                if trigger.kind().review() {
                    ensure!(
                        !self
                            .rules
                            .iter()
                            .any(|(&key, r)| Some(key) != id && trigger.same_target(&r.trigger)),
                        "This target already has a review reminder. Edit or rearm it instead."
                    );
                }
                if let Some(id) = id {
                    let rule = self.rules.get_mut(&id).context("Reminder not found")?;
                    ensure!(
                        rule.trigger.kind().review() == trigger.kind().review(),
                        "Create a new reminder to switch between reviews and ordinary reminders"
                    );
                    if rule.trigger.same_target(&trigger) {
                        rule.message = message;
                        rule.trigger = trigger;
                        if !rule.due(now) && matches!(rule.state, State::Alert | State::Snoozed(_))
                        {
                            rule.state = State::Armed;
                            rule.previous = rule.trigger.present(live);
                        }
                        return Ok(());
                    }
                }
                match &trigger {
                    Trigger::Backup { .. } => ensure!(
                        trigger.present(live) == Some(true),
                        "Reconnect the selected external drive before saving"
                    ),
                    Trigger::Project { path } => project::check_root(Path::new(path))?,
                    _ => {}
                }
                let id = match id {
                    Some(id) => id,
                    None => {
                        let id = self.next;
                        self.next = self.next.checked_add(1).context("Too many reminders")?;
                        id
                    }
                };
                let previous = trigger.present(live);
                self.rules.insert(
                    id,
                    Reminder {
                        message,
                        trigger,
                        state: State::Armed,
                        last_event: None,
                        last_verified: None,
                        discovery: Discovery::Idle,
                        previous,
                    },
                );
            }
            Change::Apply(id, action) => {
                let rule = self.rules.get_mut(&id).context("Reminder not found")?;
                match action {
                    Action::Verify => {
                        ensure!(
                            rule.state != State::Dismissed
                                && rule.trigger.connected_drive(live).is_some(),
                            "Reconnect this backup drive to record a verification"
                        );
                        rule.last_verified = Some(now);
                        rule.state = State::Armed;
                        rule.previous = Some(true);
                    }
                    Action::Recheck => {
                        ensure!(
                            rule.can_recheck(live),
                            "Reopen this project in Explorer before retrying the scan"
                        );
                        rule.discovery = Discovery::Queued(now);
                    }
                    Action::Snooze(minutes) => {
                        ensure!(
                            rule.state == State::Alert,
                            "Only an active alert can be snoozed"
                        );
                        ensure!((1..=1440).contains(&minutes), "Invalid snooze duration");
                        rule.state = State::Snoozed(now + i64::from(minutes) * 60);
                        rule.discovery = Discovery::Idle;
                    }
                    Action::Dismiss => {
                        rule.state = State::Dismissed;
                        rule.discovery = Discovery::Idle;
                    }
                    Action::Rearm => {
                        rule.previous = rule.trigger.present(live);
                        rule.state = State::Armed;
                        rule.discovery = Discovery::Idle;
                    }
                    Action::Delete => {
                        self.rules.remove(&id);
                    }
                }
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.next > 0,
            "Unknown reminder format"
        );
        let mut reviews = BTreeSet::new();
        for (&id, rule) in &self.rules {
            ensure!(
                id > 0
                    && id < self.next
                    && !rule.message.trim().is_empty()
                    && rule.message.chars().count() <= 500,
                "Invalid reminder {id}"
            );
            let trigger = &rule.trigger;
            trigger.validate()?;
            ensure!(
                rule.last_verified.is_none() || trigger.kind() == Kind::Backup,
                "Unexpected verification date"
            );
            if trigger.kind().review() {
                ensure!(
                    reviews.insert((trigger.kind(), trigger.input().to_lowercase())),
                    "Duplicate review target"
                );
            }
            ensure!(
                rule.last_event.is_some()
                    || !matches!(rule.state, State::Snoozed(_) | State::Alert),
                "Alert has no originating event"
            );
        }
        Ok(())
    }
}

pub struct Store {
    ordinary: DataFile,
    reviews: DataFile,
    next: u64,
}

struct DataFile {
    path: PathBuf,
    saved: Option<Vec<u8>>,
    canonical: Vec<u8>,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl DataFile {
    fn open(path: PathBuf, reviews: bool) -> Result<(Self, Book)> {
        let saved = read(&path)?;
        let book: Book = saved
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?
            .unwrap_or_default();
        book.validate()?;
        ensure!(
            book.rules
                .values()
                .all(|rule| rule.trigger.kind().review() == reviews),
            "Unexpected reminder type in {}",
            path.display()
        );
        let canonical = serde_json::to_vec_pretty(&book)?;
        Ok((
            Self {
                path,
                saved,
                canonical,
            },
            book,
        ))
    }

    fn check(&self) -> Result<()> {
        ensure!(
            read(&self.path)? == self.saved,
            "{} changed outside Tomorrow. Restart to reload it.",
            self.path.display()
        );
        Ok(())
    }

    fn save(&mut self, book: &Book) -> Result<()> {
        let data = serde_json::to_vec_pretty(book)?;
        if self.saved.is_some() && self.canonical == data {
            return Ok(());
        }
        let mut stage = tempfile::Builder::new()
            .prefix("reminders-")
            .tempfile_in(self.path.parent().context("Missing data directory")?)?;
        stage.write_all(&data)?;
        stage.as_file().sync_all()?;
        self.check()?;
        if self.saved.is_some() {
            stage.persist(&self.path)?;
        } else {
            stage.persist_noclobber(&self.path)?;
        }
        self.canonical = data.clone();
        self.saved = Some(data);
        Ok(())
    }
}

impl Store {
    pub fn open(directory: &Path) -> Result<(Self, Book)> {
        // Older builds reject new trigger variants. Leave their file independently usable,
        // assigning runtime IDs to the separate review book after the legacy sequence.
        let (ordinary, mut book) = DataFile::open(directory.join("reminders.json"), false)
            .context("Cannot load reminders.json")?;
        let (reviews, extra) = DataFile::open(directory.join("reviews.json"), true)
            .context("Cannot load reviews.json")?;
        let next = book.next;
        for rule in extra.rules.into_values() {
            book.rules.insert(book.next, rule);
            book.next = book.next.checked_add(1).context("Too many reminders")?;
        }
        Ok((
            Self {
                ordinary,
                reviews,
                next,
            },
            book,
        ))
    }

    pub fn save(&mut self, book: &Book) -> Result<()> {
        book.validate()?;
        self.ordinary.check()?;
        self.reviews.check()?;
        let mut regular = Book {
            next: self.next,
            ..Book::default()
        };
        let mut reviews = Book::default();
        for (&id, rule) in &book.rules {
            if rule.trigger.kind().review() {
                reviews.rules.insert(reviews.next, rule.clone());
                reviews.next += 1;
            } else {
                regular.next = regular.next.max(id + 1);
                regular.rules.insert(id, rule.clone());
            }
        }
        if self.ordinary.saved.is_some() || !regular.rules.is_empty() || reviews.rules.is_empty() {
            self.ordinary.save(&regular)?;
            self.next = regular.next;
        }
        if self.reviews.saved.is_some() || !reviews.rules.is_empty() {
            self.reviews.save(&reviews)?;
        }
        Ok(())
    }
}
