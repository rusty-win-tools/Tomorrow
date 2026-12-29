use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf, Prefix},
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Device,
    Folder,
    Network,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Device, Self::Folder, Self::Network];

    pub fn title(self) -> &'static str {
        match self {
            Self::Device => "Device",
            Self::Folder => "Folder",
            Self::Network => "Network",
        }
    }

    pub fn condition(self) -> &'static str {
        match self {
            Self::Device => "Device connects",
            Self::Folder => "Folder opens in Explorer",
            Self::Network => "Network connects",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub key: String,
    pub name: String,
}

pub type Live = BTreeMap<Kind, Result<Vec<Choice>, String>>;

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
            Kind::Folder => {
                let path =
                    folder_path(input).context("Choose an absolute folder path without ..")?;
                Ok(Self::Folder { path })
            }
            Kind::Network => {
                let profile = selected.filter(|c| c.name == input).map(|c| c.key.clone());
                Ok(Self::Network {
                    profile,
                    name: input.into(),
                })
            }
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Device { .. } => Kind::Device,
            Self::Folder { .. } => Kind::Folder,
            Self::Network { .. } => Kind::Network,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Folder { path } => path,
            Self::Device { name, .. } | Self::Network { name, .. } => name,
        }
    }

    pub fn input(&self) -> &str {
        match self {
            Self::Device { instance, .. } => instance,
            _ => self.name(),
        }
    }

    pub fn selection(&self) -> Option<Choice> {
        let key = match self {
            Self::Device { instance, .. } => instance,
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
        let choices = live.get(&self.kind())?.as_ref().ok()?;
        Some(choices.iter().any(|v| match self {
            Self::Device { instance, .. } => v.key.eq_ignore_ascii_case(instance),
            Self::Network {
                profile: Some(id), ..
            } => v.key.eq_ignore_ascii_case(id),
            Self::Network {
                profile: None,
                name,
            } => v.name.to_lowercase() == name.to_lowercase(),
            Self::Folder { path } => v.key.to_lowercase() == path.to_lowercase(),
        }))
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    pub message: String,
    pub trigger: Trigger,
    pub state: State,
    pub last_event: Option<i64>,
    // The first successful observation after launch establishes a baseline, not an arrival.
    #[serde(skip)]
    pub previous: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Snooze(u32),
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
            match rule.state {
                State::Armed => {
                    let Some(present) = rule.trigger.present(live) else {
                        continue;
                    };
                    if rule.previous.replace(present) != Some(false) || !present {
                        continue;
                    }
                    rule.last_event = Some(now);
                }
                State::Snoozed(until) if now >= until => {}
                _ => continue,
            }
            rule.state = State::Alert;
            alert = true;
        }
        alert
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
                if let Some(id) = id {
                    let rule = self.rules.get_mut(&id).context("Reminder not found")?;
                    if rule.trigger == trigger {
                        rule.message = message;
                        return Ok(());
                    }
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
                        previous,
                    },
                );
            }
            Change::Apply(id, action) => {
                let rule = self.rules.get_mut(&id).context("Reminder not found")?;
                match action {
                    Action::Snooze(minutes) => {
                        ensure!(
                            rule.state == State::Alert,
                            "Only an active alert can be snoozed"
                        );
                        ensure!((1..=1440).contains(&minutes), "Invalid snooze duration");
                        rule.state = State::Snoozed(now + i64::from(minutes) * 60);
                    }
                    Action::Dismiss => rule.state = State::Dismissed,
                    Action::Rearm => {
                        rule.previous = rule.trigger.present(live);
                        rule.state = State::Armed;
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
        for (&id, rule) in &self.rules {
            ensure!(
                id > 0
                    && id < self.next
                    && !rule.message.trim().is_empty()
                    && rule.message.chars().count() <= 500,
                "Invalid reminder {id}"
            );
            let trigger = &rule.trigger;
            let validated = Trigger::from_input(
                trigger.kind(),
                trigger.input(),
                trigger.selection().as_ref(),
            )?;
            ensure!(&validated == trigger, "Invalid reminder target");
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
    path: PathBuf,
    saved: Option<Vec<u8>>,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl Store {
    pub fn open(directory: &Path) -> Result<(Self, Book)> {
        let path = directory.join("reminders.json");
        let saved = read(&path)?;
        let book: Book = saved
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?
            .unwrap_or_default();
        book.validate()?;
        Ok((Self { path, saved }, book))
    }

    pub fn save(&mut self, book: &Book) -> Result<()> {
        book.validate()?;
        let data = serde_json::to_vec_pretty(book)?;
        let mut stage = tempfile::Builder::new()
            .prefix("reminders-")
            .tempfile_in(self.path.parent().context("Missing data directory")?)?;
        stage.write_all(&data)?;
        stage.as_file().sync_all()?;
        ensure!(
            read(&self.path)? == self.saved,
            "The reminders file changed outside Tomorrow. Restart to reload it."
        );
        if self.saved.is_some() {
            stage.persist(&self.path)?;
        } else {
            stage.persist_noclobber(&self.path)?;
        }
        self.saved = Some(data);
        Ok(())
    }
}
