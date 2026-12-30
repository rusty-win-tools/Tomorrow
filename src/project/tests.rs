use super::*;
use std::os::windows::fs::{symlink_dir, symlink_file};

fn fixture() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("tomorrow-notes-")
        .tempdir_in(std::env::current_dir()?)?)
}

#[test]
fn real_checkboxes_keep_unicode_source_lines_and_notes_are_not_edited() -> Result<()> {
    let root = fixture()?;
    let dir = root.path().join("Plans & ideas");
    fs::create_dir(&dir)?;
    let note = dir.join("Work.MD");
    let original = "\u{feff}# Plan\r\n- [x] done\r\n- [ ] Review café\r\n  * [ ] 子任务\r\n\
                    - [X] also done\r\n\r\n```md\r\n- [ ] example\r\n```\r\n\r\n\
                    1. [ ] Final check\r\n\r\nText [ ] is not a task\r\n";
    fs::write(&note, original)?;
    let report = scan(root.path())?;
    let tasks: Vec<_> = report
        .tasks
        .iter()
        .map(|t| (t.line, t.text.as_str()))
        .collect();
    assert_eq!(
        tasks,
        [(3, "Review café"), (4, "子任务"), (11, "Final check")]
    );
    let task = &report.tasks[0];
    assert_eq!(task.file, Path::new(r"Plans & ideas\Work.MD"));
    assert_eq!(source(root.path(), task)?.0, note);
    assert_eq!(fs::read_to_string(&note)?, original);
    fs::write(dir.join(".ignore"), "Work.MD")?;
    assert!(source(root.path(), task).is_err());
    fs::remove_file(dir.join(".ignore"))?;
    fs::write(&note, original.replace("[ ] Review", "[x] Review"))?;
    assert!(source(root.path(), task).is_err());
    Ok(())
}

#[test]
fn nested_ignores_exclusions_and_unreadable_rules_are_respected() -> Result<()> {
    let temp = fixture()?;
    let root = temp.path();
    fs::write(
        root.join(".gitignore"),
        "ignored/\n*.draft.md\n!keep.draft.md\n",
    )?;
    fs::write(root.join(".tomorrowignore"), "private.md\n")?;
    for name in [
        "ignored",
        "node_modules",
        ".hidden",
        "target",
        "docs",
        "invalid",
    ] {
        fs::create_dir(root.join(name))?;
        fs::write(root.join(name).join("local.md"), "- [ ] skipped")?;
    }
    fs::write(root.join(r"invalid\.ignore"), [0xff])?;
    fs::write(root.join(r"docs\.ignore"), "local.md\n")?;
    for name in [
        "secret.draft.md",
        "private.md",
        "Tasks.txt",
        r"docs\a.draft.md",
    ] {
        fs::write(root.join(name), "- [ ] skipped")?;
    }
    fs::write(root.join("keep.draft.md"), "- [ ] root")?;
    fs::write(root.join(r"docs\Now.markdown"), "- [ ] nested")?;
    fs::write(root.join("binary.md"), b"- [ ] false\0")?;
    let report = scan(root)?;
    assert_eq!(
        report
            .tasks
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>(),
        ["root", "nested"]
    );
    assert_eq!(report.skipped, 2);
    Ok(())
}

#[test]
fn bounded_walk_reports_skips_depth_and_task_limits() -> Result<()> {
    let temp = fixture()?;
    let root = temp.path();
    File::create(root.join("large.md"))?.set_len(MAX_NOTE_BYTES + 1)?;
    let deep = (0..=MAX_DEPTH).fold(root.to_path_buf(), |path, _| path.join("nest"));
    fs::create_dir_all(&deep)?;
    fs::write(deep.join("too-deep.md"), "- [ ] outside depth")?;
    let report = scan(root)?;
    assert!(report.tasks.is_empty());
    assert_eq!(report.skipped, 1);
    assert!(report.limited);
    fs::write(root.join("tasks.md"), "- [ ] check\n".repeat(MAX_TASKS + 3))?;
    let report = scan(root)?;
    assert_eq!(report.tasks.len(), MAX_TASKS);
    assert_eq!(report.tasks.last().unwrap().line, MAX_TASKS);
    assert!(report.limited);
    Ok(())
}

#[test]
fn cannot_select_an_entire_disk_a_share_or_an_alternate_stream() {
    for path in [
        r"C:\",
        r"\\host\share\project",
        r"C:\work\..\docs",
        r"C:\work:notes",
        r"C:relative",
    ] {
        assert!(!valid_root(Path::new(path)), "{path}");
    }
}

#[test]
fn linked_directories_files_and_ignore_files_do_not_expand_scope() -> Result<()> {
    let temp = fixture()?;
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    fs::create_dir(&root)?;
    fs::create_dir(&outside)?;
    let other = outside.join("note.md");
    fs::write(&other, "- [ ] not opted in")?;
    fs::hard_link(&other, root.join("alias.md"))?;
    assert!(scan(&root)?.tasks.is_empty());
    fs::remove_file(root.join("alias.md"))?;
    let link = root.join("shortcut");
    if let Err(e) = symlink_dir(&outside, &link) {
        // Creating symlinks requires Developer Mode or the corresponding Windows privilege.
        if e.raw_os_error() == Some(1314) {
            eprintln!("Skipping symlink creation: Windows did not grant the required privilege.");
            return Ok(());
        }
        return Err(e.into());
    }
    symlink_file(&other, root.join("note.md"))?;
    assert!(scan(&root)?.tasks.is_empty());
    assert!(scan(&link).is_err());
    symlink_file(&other, root.join(".ignore"))?;
    assert!(scan(&root).is_err());
    Ok(())
}
