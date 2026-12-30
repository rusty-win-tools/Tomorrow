use anyhow::{Context, Result, ensure};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use pulldown_cmark::{Event, Options, Parser};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata},
    io::{ErrorKind, Read},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDriveTypeW, GetFileInformationByHandle,
    },
    System::{
        SystemInformation::GetSystemDirectoryW,
        WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    },
};

#[cfg(test)]
mod tests;

const MAX_DEPTH: usize = 6;
const MAX_ENTRIES: usize = 4096;
const MAX_DIRECTORIES: usize = 128;
const MAX_NOTES: usize = 128;
const MAX_NOTE_BYTES: u64 = 256 * 1024;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TASKS: usize = 100;
const MAX_TIME: Duration = Duration::from_secs(3);
const IGNORE_FILES: [&str; 3] = [".gitignore", ".ignore", ".tomorrowignore"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub file: PathBuf,
    pub line: usize,
    pub text: String,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Report {
    pub tasks: Vec<Task>,
    pub notes: usize,
    pub skipped: usize,
    pub limited: bool,
}

pub fn valid_root(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && path.file_name().is_some()
        && parts.enumerate().all(|(i, p)| {
            i < 128
                && matches!(p, Component::Normal(name) if name.to_str().is_some_and(ordinary_name))
        })
}

fn ordinary_name(name: &str) -> bool {
    !name.contains([':', '*', '?', '"', '<', '>', '|'])
        && !name.ends_with(['.', ' '])
        && !name.chars().any(char::is_control)
}

fn linked_or_offline(meta: &Metadata) -> bool {
    meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) != 0
}

// Keep directory names pinned without delete sharing while descending. Do not follow a
// junction, symlink or cloud placeholder, including in the selected root's ancestors.
fn pin(path: &Path) -> Result<File> {
    let handle = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    ensure!(
        !linked_or_offline(&handle.metadata()?),
        "Choose an available folder without links or reparse points"
    );
    Ok(handle)
}

fn directory(path: &Path) -> Result<File> {
    let handle = pin(path)?;
    ensure!(handle.metadata()?.is_dir(), "Select a folder, not a file");
    Ok(handle)
}

fn pin_root(root: &Path) -> Result<Vec<File>> {
    ensure!(valid_root(root), "Choose a local project subfolder");
    let mut parents: Vec<_> = root.ancestors().collect();
    parents.reverse();
    let drive: Vec<_> = parents[0].as_os_str().encode_wide().chain([0]).collect();
    ensure!(
        matches!(
            unsafe { GetDriveTypeW(drive.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE
        ),
        "Choose an available folder on a local disk"
    );
    parents.into_iter().map(directory).collect()
}

pub fn check_root(root: &Path) -> Result<()> {
    pin_root(root).context("Project folder unavailable")?;
    Ok(())
}

fn note(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn excluded(path: &Path, meta: &Metadata) -> bool {
    if linked_or_offline(meta)
        || meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
    {
        return true;
    }
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    !ordinary_name(name)
        || name.starts_with('.')
        || (meta.is_dir()
            && [
                "node_modules",
                "target",
                "build",
                "dist",
                "vendor",
                "bin",
                "obj",
                "__pycache__",
            ]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s)))
}

struct Scan<'a> {
    root: &'a Path,
    started: Instant,
    entries: usize,
    directories: usize,
    notes: usize,
    bytes: u64,
    ignores: Vec<Gitignore>,
    report: Report,
}

impl<'a> Scan<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            started: Instant::now(),
            entries: 0,
            directories: 0,
            notes: 0,
            bytes: 0,
            ignores: Vec::new(),
            report: Report::default(),
        }
    }

    fn finished(&mut self) -> bool {
        let stop = self.started.elapsed() >= MAX_TIME
            || self.bytes >= MAX_BYTES
            || self.notes >= MAX_NOTES
            || self.report.tasks.len() >= MAX_TASKS;
        self.report.limited |= stop;
        stop
    }

    fn read_text(&mut self, path: &Path, limit: u64) -> Result<String> {
        let file = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = file.metadata()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            meta.is_file()
                && !linked_or_offline(&meta)
                && meta.len() <= limit
                && unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                && info.nNumberOfLinks == 1,
            "Not a supported local text file"
        );
        if self.bytes + meta.len() > MAX_BYTES {
            self.report.limited = true;
            anyhow::bail!("Scan byte limit reached");
        }
        self.bytes += meta.len();
        let mut text = String::new();
        let size = file.take(meta.len()).read_to_string(&mut text)?;
        ensure!(
            size as u64 == meta.len() && !text.contains('\0'),
            "Not readable UTF-8 text"
        );
        Ok(text)
    }

    // Build matchers only from bounded, local files. Invalid or linked ignore files
    // fail closed for this directory rather than exposing intentionally hidden notes.
    fn ignores_for(&mut self, dir: &Path) -> Result<Gitignore> {
        let mut builder = GitignoreBuilder::new(dir);
        builder.case_insensitive(true)?;
        for name in IGNORE_FILES {
            let path = dir.join(name);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(meta) => ensure!(!linked_or_offline(&meta), "Linked ignore file"),
            }
            let rules = self.read_text(&path, 32 * 1024)?;
            for (index, line) in rules.trim_start_matches('\u{feff}').lines().enumerate() {
                ensure!(index < 512 && line.len() <= 1024, "Ignore file too large");
                ensure!(
                    builder.add_line(None, line).is_ok(),
                    "Invalid ignore pattern"
                );
            }
        }
        builder
            .build()
            .map_err(|_| anyhow::anyhow!("Invalid ignore file"))
    }

    fn ignored(&self, path: &Path, dir: bool) -> bool {
        self.ignores
            .iter()
            .rev()
            .map(|rules| rules.matched(path, dir))
            .find(|m| !m.is_none())
            .is_some_and(|m| m.is_ignore())
    }

    fn parse(&mut self, path: &Path) -> Result<()> {
        let text = self.read_text(path, MAX_NOTE_BYTES)?;
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text
        };
        let text = text.trim_start_matches('\u{feff}');
        let file = path.strip_prefix(self.root)?;
        let mut line = 1;
        let mut last = 0;
        self.report.notes += 1;
        for (event, span) in Parser::new_ext(text, Options::ENABLE_TASKLISTS).into_offset_iter() {
            if !matches!(event, Event::TaskListMarker(false)) {
                continue;
            }
            line += text[last..span.start]
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
            last = span.start;
            let value = text[span.end..].lines().next().unwrap_or_default().trim();
            if value.is_empty() {
                continue;
            }
            let mut chars = value.chars();
            let mut label: String = chars.by_ref().take(280).collect();
            if chars.next().is_some() {
                label.push('…');
            }
            self.report.tasks.push(Task {
                file: file.into(),
                line,
                text: label,
            });
            if self.report.tasks.len() == MAX_TASKS {
                self.report.limited = true;
                break;
            }
        }
        Ok(())
    }

    fn visit(&mut self, dir: &Path, depth: usize) -> Result<()> {
        self.directories += 1;
        let rules = self
            .ignores_for(dir)
            .context("Cannot safely apply project ignore files")?;
        let entries = fs::read_dir(dir)?;
        self.ignores.push(rules);
        let mut children = Vec::new();
        for entry in entries {
            if self.entries == MAX_ENTRIES || self.finished() {
                self.report.limited = true;
                break;
            }
            self.entries += 1;
            let Ok((path, meta)) = entry.and_then(|e| Ok((e.path(), e.metadata()?))) else {
                self.report.skipped += 1;
                continue;
            };
            if (meta.is_dir() || (meta.is_file() && note(&path)))
                && !excluded(&path, &meta)
                && !self.ignored(&path, meta.is_dir())
            {
                children.push((meta.is_dir(), path));
            }
        }
        children.sort_unstable();
        for (dir, path) in children {
            if self.finished() {
                break;
            }
            let result = if dir {
                if depth == MAX_DEPTH
                    || self.directories == MAX_DIRECTORIES
                    || self.entries == MAX_ENTRIES
                {
                    self.report.limited = true;
                    continue;
                }
                directory(&path).and_then(|_pin| self.visit(&path, depth + 1))
            } else {
                self.notes += 1;
                self.parse(&path)
            };
            if result.is_err() {
                self.report.skipped += 1;
            }
        }
        self.ignores.pop();
        Ok(())
    }
}

pub fn scan(root: &Path) -> Result<Report> {
    let _pins = pin_root(root)?;
    let mut scan = Scan::new(root);
    scan.visit(root, 0)?;
    Ok(scan.report)
}

fn source(root: &Path, task: &Task) -> Result<(PathBuf, Vec<File>)> {
    ensure!(
        note(&task.file)
            && task
                .file
                .components()
                .all(|p| matches!(p, Component::Normal(_))),
        "Invalid note location"
    );
    let mut pins = pin_root(root)?;
    let mut scan = Scan::new(root);
    let mut path = root.to_path_buf();
    for part in task.file.components() {
        let rules = scan.ignores_for(&path)?;
        scan.ignores.push(rules);
        path.push(part);
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            !excluded(&path, &meta) && !scan.ignored(&path, meta.is_dir()),
            "Source no longer in scope"
        );
        pins.push(pin(&path)?);
    }
    scan.parse(&path)?;
    ensure!(
        scan.report.tasks.contains(task),
        "Task changed. Recheck the project before opening it."
    );
    Ok((path, pins))
}

pub fn open_source(root: &Path, task: &Task) -> Result<()> {
    let (path, _pins) = source(root, task)?;
    let mut buffer = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        len > 0 && len < buffer.len(),
        "Cannot locate Windows Notepad"
    );
    let system = PathBuf::from(OsString::from_wide(&buffer[..len]));
    Command::new(system.join("notepad.exe"))
        .arg(path)
        .spawn()
        .context("Cannot start Windows Notepad. Copy the location instead.")?;
    Ok(())
}
