use super::*;

fn choice(key: &str, name: &str) -> Choice {
    Choice {
        key: key.into(),
        name: name.into(),
    }
}

fn live(kind: Kind, choices: Vec<Choice>) -> Live {
    Live::from([(kind, Ok(choices))])
}

fn add(trigger: Trigger) -> Change {
    Change::Save {
        id: None,
        message: "Pack the adapter".into(),
        trigger,
    }
}

fn fixture() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("tomorrow-test-")
        .tempdir_in(std::env::current_dir()?)?)
}

#[test]
fn present_at_launch_failed_read_and_duplicate_samples_are_not_arrivals() -> Result<()> {
    let selected = choice(r"USB\VID_1234\A1", "Camera");
    let target = Trigger::from_input(Kind::Device, &selected.key, Some(&selected))?;
    let present = live(Kind::Device, vec![choice(r"usb\vid_1234\a1", "Renamed")]);
    let different = live(Kind::Device, vec![choice(r"USB\VID_1234\A10", "Camera")]);
    let unknown = Live::from([(Kind::Device, Err("Unavailable".into()))]);
    let mut book = Book::default();
    book.apply(add(target), &Live::new(), 1)?;
    assert!(!book.observe(&present, 2));
    assert!(!book.observe(&unknown, 3));
    assert!(!book.observe(&present, 4));
    assert!(!book.observe(&different, 5));
    assert!(!book.observe(&different, 50_000));
    assert!(book.observe(&present, 50_001));
    assert!(!book.observe(&present, 50_002));
    book.apply(Change::Apply(1, Action::Rearm), &present, 50_003)?;
    assert!(!book.observe(&present, 50_004));
    assert!(!book.observe(&different, 50_005));
    assert!(book.observe(&present, 50_006));
    assert_eq!(book.rules[&1].last_event, Some(50_006));
    Ok(())
}

#[test]
fn explorer_matches_the_exact_normalized_path_and_editing_resets_the_baseline() -> Result<()> {
    let root = fixture()?;
    let folder = root.path().join("Prøject A");
    fs::create_dir(&folder)?;
    let path = folder.to_str().unwrap();
    let trigger = Trigger::from_input(Kind::Folder, &format!("{path}\\"), None)?;
    assert!(Trigger::from_input(Kind::Folder, "relative", None).is_err());
    assert!(Trigger::from_input(Kind::Folder, &format!("{path}\\.."), None).is_err());
    let mut book = Book::default();
    book.apply(add(trigger), &Live::new(), 0)?;
    let nearby = live(
        Kind::Folder,
        vec![
            choice(&format!("{path}2"), "Other"),
            choice(&format!("{path}\\child"), "Child"),
        ],
    );
    let opened = live(Kind::Folder, vec![choice(&path.to_uppercase(), "Project")]);
    assert!(!book.observe(&nearby, 1));
    assert!(book.observe(&opened, 2));
    let new = Trigger::from_input(Kind::Network, "Office", None)?;
    let office = live(Kind::Network, vec![choice("one", "Office")]);
    book.apply(
        Change::Save {
            id: Some(1),
            trigger: new,
            message: "Review plan".into(),
        },
        &office,
        3,
    )?;
    assert_eq!(book.rules[&1].state, State::Armed);
    assert!(!book.observe(&office, 4));
    assert!(!book.observe(&live(Kind::Network, vec![]), 5));
    assert!(book.observe(&office, 6));
    Ok(())
}

#[test]
fn selected_network_uses_its_profile_not_a_similarly_named_network() -> Result<()> {
    let profile = choice("profile-A", "Office North");
    let bound = Trigger::from_input(Kind::Network, &profile.name, Some(&profile))?;
    let named = Trigger::from_input(Kind::Network, &profile.name, None)?;
    let other = live(Kind::Network, vec![choice("profile-B", "office NORTH")]);
    let similar = live(
        Kind::Network,
        vec![choice("profile-B", "Office North Guest")],
    );
    let renamed = live(Kind::Network, vec![choice("profile-a", "Renamed")]);
    let mut book = Book::default();
    book.apply(add(bound), &similar, 0)?;
    book.apply(add(named), &similar, 0)?;
    assert!(book.observe(&other, 1));
    assert_eq!(book.rules[&1].state, State::Armed);
    assert_eq!(book.rules[&2].state, State::Alert);
    assert!(book.observe(&renamed, 2));
    assert_eq!(book.rules[&1].state, State::Alert);
    Ok(())
}

#[test]
fn only_real_alerts_can_be_snoozed_and_pending_states_survive_restart() -> Result<()> {
    let dir = fixture()?;
    let (mut store, mut book) = Store::open(dir.path())?;
    let target = Trigger::from_input(Kind::Network, "Studio", None)?;
    let offline = live(Kind::Network, vec![]);
    let online = live(Kind::Network, vec![choice("a", "Studio")]);
    book.apply(add(target.clone()), &offline, 1)?;
    assert!(
        book.apply(Change::Apply(1, Action::Snooze(10)), &offline, 1)
            .is_err()
    );
    assert!(book.observe(&online, 2));
    book.apply(Change::Apply(1, Action::Snooze(10)), &online, 3)?;
    store.save(&book)?;
    let (mut store, mut book) = Store::open(dir.path())?;
    assert!(!book.observe(&offline, 602));
    assert!(book.observe(&offline, 603));
    assert!(!book.observe(&online, 604));
    assert_eq!(book.rules[&1].last_event, Some(2));
    book.apply(
        Change::Save {
            id: Some(1),
            message: "Edited".into(),
            trigger: target,
        },
        &online,
        605,
    )?;
    store.save(&book)?;
    let (mut store, mut book) = Store::open(dir.path())?;
    assert_eq!(book.rules[&1].message, "Edited");
    assert_eq!(book.rules[&1].state, State::Alert);
    book.apply(Change::Apply(1, Action::Dismiss), &online, 606)?;
    assert!(!book.observe(&offline, 607));
    assert!(!book.observe(&online, 608));
    book.apply(Change::Apply(1, Action::Rearm), &offline, 609)?;
    store.save(&book)?;
    let (mut store, mut book) = Store::open(dir.path())?;
    assert!(!book.observe(&online, 610));
    book.apply(Change::Apply(1, Action::Delete), &online, 611)?;
    store.save(&book)?;
    assert!(Store::open(dir.path())?.1.rules.is_empty());
    Ok(())
}

#[test]
fn damaged_or_externally_modified_data_is_preserved() -> Result<()> {
    let dir = fixture()?;
    let (mut store, book) = Store::open(dir.path())?;
    store.save(&book)?;
    let path = dir.path().join("reminders.json");
    fs::write(&path, b"unexpected external contents")?;
    assert!(store.save(&book).is_err());
    assert!(Store::open(dir.path()).is_err());
    assert_eq!(fs::read_to_string(&path)?, "unexpected external contents");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

const DRIVE_A: &str = "9e6282c8-97bd-4f60-a80f-4f60accc1f1d";
const DRIVE_B: &str = "82fdfa23-f83d-46fb-8156-cc0c5c942c64";

fn backup(drive: &Choice, interval: u16) -> Result<Trigger> {
    let mut trigger = Trigger::from_input(Kind::Backup, &drive.key, Some(drive))?;
    if let Trigger::Backup { days, .. } = &mut trigger {
        *days = interval;
    }
    Ok(trigger)
}

#[test]
fn backup_requires_the_selected_volume_and_a_due_return_even_after_restart() -> Result<()> {
    let dir = fixture()?;
    let (mut store, mut book) = Store::open(dir.path())?;
    let selected = choice(DRIVE_A, "E: USB");
    let attached = live(Kind::Backup, vec![selected.clone()]);
    let other = live(Kind::Backup, vec![choice(DRIVE_B, "E: USB")]);
    let returned = live(
        Kind::Backup,
        vec![choice(&DRIVE_A.to_uppercase(), "G: USB")],
    );
    let unknown = Live::from([(Kind::Backup, Err("busy".into()))]);
    assert!(Trigger::from_input(Kind::Backup, "E:", None).is_err());
    assert!(book.apply(add(backup(&selected, 7)?), &other, 0).is_err());
    book.apply(add(backup(&selected, 7)?), &attached, 1)?;
    assert!(
        book.apply(add(backup(&selected, 30)?), &attached, 2)
            .is_err()
    );
    assert!(!book.observe(&unknown, 3));
    assert!(!book.observe(&attached, 4));
    assert!(!book.observe(&other, 5));
    assert!(book.observe(&returned, 6));
    assert!(!book.observe(&returned, 7));
    book.apply(Change::Apply(1, Action::Snooze(10)), &returned, 8)?;
    store.save(&book)?;
    let (mut store, mut book) = Store::open(dir.path())?;
    assert!(!book.observe(&returned, 607));
    assert!(!book.observe(&other, 608));
    assert!(book.observe(&returned, 609));
    assert!(
        book.apply(Change::Apply(1, Action::Verify), &other, 610)
            .is_err()
    );
    book.apply(Change::Apply(1, Action::Verify), &returned, 611)?;
    store.save(&book)?;
    let (_, mut book) = Store::open(dir.path())?;
    let due = 611 + 7 * 86_400;
    assert_eq!(book.rules[&1].last_verified, Some(611));
    assert_eq!(book.rules[&1].due_at(), Some(due));
    assert!(!book.observe(&other, 612));
    assert!(!book.observe(&attached, due - 1));
    assert!(!book.observe(&attached, due));
    assert!(!book.observe(&other, due + 1));
    assert!(book.observe(&returned, due + 2));
    Ok(())
}

#[test]
fn changing_the_interval_keeps_review_history_but_retargeting_never_transfers_it() -> Result<()> {
    let selected = choice(DRIVE_A, "E:");
    let replacement = choice(DRIVE_B, "F:");
    let attached = live(Kind::Backup, vec![selected.clone(), replacement.clone()]);
    let mut book = Book::default();
    book.apply(add(backup(&selected, 1)?), &attached, 1)?;
    book.apply(Change::Apply(1, Action::Verify), &attached, 2)?;
    assert!(!book.observe(&live(Kind::Backup, vec![]), 3));
    assert!(book.observe(&attached, 86_402));
    let edit = |trigger| Change::Save {
        id: Some(1),
        message: "Check recovery".into(),
        trigger,
    };
    book.apply(edit(backup(&selected, 30)?), &attached, 86_403)?;
    assert_eq!(book.rules[&1].last_verified, Some(2));
    assert_eq!(book.rules[&1].state, State::Armed);
    assert!(!book.rules[&1].due(86_403));
    assert!(
        book.apply(edit(backup(&replacement, 0)?), &attached, 86_404)
            .is_err()
    );
    book.apply(edit(backup(&replacement, 30)?), &attached, 86_405)?;
    assert!(book.rules[&1].last_verified.is_none());
    assert!(book.rules[&1].due(86_405));
    assert!(!book.observe(&attached, 86_406));
    Ok(())
}

fn complete(book: &mut Book, live: &Live) -> Result<ScanEffect> {
    let jobs = book.take_scans();
    assert_eq!(jobs.len(), 1);
    let report = project::scan(Path::new(&jobs[0].path))?;
    Ok(book.finish_scan(&jobs[0], Ok(report), live))
}

#[test]
fn project_returns_aggregate_tasks_once_and_never_persist_note_contents() -> Result<()> {
    let directory = fixture()?;
    let root = directory.path().join("Project");
    fs::create_dir(&root)?;
    let path = root.to_str().unwrap();
    let note = root.join("personal-plan.md");
    fs::write(&note, "- [x] finished")?;
    let opened = live(Kind::Folder, vec![choice(path, "Project")]);
    let away = live(
        Kind::Folder,
        vec![choice(&format!(r"{path}\child"), "child")],
    );
    let (mut store, mut book) = Store::open(directory.path())?;
    let trigger = Trigger::from_input(Kind::Project, path, None)?;
    book.apply(add(trigger), &opened, 1)?;
    let duplicate =
        Trigger::from_input(Kind::Project, &format!("{}\\", path.to_uppercase()), None)?;
    assert!(book.apply(add(duplicate), &opened, 2).is_err());
    assert!(!book.observe(&opened, 3));
    assert!(book.take_scans().is_empty());
    assert!(!book.observe(&away, 4));
    assert!(!book.observe(&opened, 5));
    assert_eq!(complete(&mut book, &opened)?, ScanEffect::Quiet);
    assert_eq!(book.rules[&1].state, State::Armed);
    fs::write(&note, "- [ ] Check draft\n- [ ] Email plans")?;
    assert!(!book.observe(&opened, 6));
    assert!(book.take_scans().is_empty());
    assert!(!book.observe(&away, 7));
    assert!(!book.observe(&opened, 8));
    assert_eq!(complete(&mut book, &opened)?, ScanEffect::Alert);
    let Discovery::Ready(report) = &book.rules[&1].discovery else {
        panic!("expected report")
    };
    assert_eq!(report.tasks.len(), 2);
    assert_eq!(report.tasks[1].line, 2);
    assert_eq!(book.rules[&1].last_event, Some(8));
    assert!(!book.observe(&away, 9));
    assert!(!book.observe(&opened, 10));
    assert!(book.take_scans().is_empty());
    store.save(&book)?;
    let saved = fs::read_to_string(directory.path().join("reviews.json"))?;
    assert!(!saved.contains("personal-plan.md") && !saved.contains("Check draft"));
    let (_, mut restored) = Store::open(directory.path())?;
    assert!(!restored.observe(&opened, 11));
    assert_eq!(complete(&mut restored, &opened)?, ScanEffect::Quiet);
    assert_eq!(restored.rules[&1].state, State::Alert);
    fs::write(&note, "- [X] Check draft\n- [x] Email plans")?;
    restored.apply(Change::Apply(1, Action::Recheck), &opened, 12)?;
    assert!(!restored.observe(&opened, 13));
    assert_eq!(complete(&mut restored, &opened)?, ScanEffect::Save);
    assert_eq!(restored.rules[&1].state, State::Armed);
    assert!(!restored.observe(&opened, 14));
    assert!(restored.take_scans().is_empty());
    Ok(())
}

#[test]
fn ordinary_folders_do_not_scan_and_paused_projects_reject_late_results() -> Result<()> {
    let temp = fixture()?;
    let path = temp.path().to_str().unwrap();
    fs::write(temp.path().join("tasks.md"), "- [ ] start")?;
    let away = live(Kind::Folder, vec![]);
    let opened = live(Kind::Folder, vec![choice(path, "Project")]);
    let mut book = Book::default();
    book.apply(
        add(Trigger::from_input(Kind::Folder, path, None)?),
        &away,
        0,
    )?;
    assert!(book.observe(&opened, 1));
    assert!(book.take_scans().is_empty());
    book.apply(
        add(Trigger::from_input(Kind::Project, path, None)?),
        &away,
        2,
    )?;
    assert!(!book.observe(&opened, 3));
    let job = book.take_scans().pop().unwrap();
    assert!(!book.observe(&opened, 4));
    assert!(book.take_scans().is_empty());
    let report = project::scan(temp.path())?;
    book.apply(Change::Apply(2, Action::Dismiss), &opened, 5)?;
    assert_eq!(
        book.finish_scan(&job, Ok(report), &opened),
        ScanEffect::Quiet
    );
    assert_eq!(book.rules[&2].state, State::Dismissed);
    assert_eq!(book.rules[&2].discovery, Discovery::Idle);
    Ok(())
}

#[test]
fn project_retries_are_explicit_and_snoozes_recheck_the_actual_notes() -> Result<()> {
    let dir = fixture()?;
    let path = dir.path().to_str().unwrap();
    let note = dir.path().join("plan.md");
    fs::write(&note, "- [ ] check")?;
    let away = live(Kind::Folder, vec![]);
    let opened = live(Kind::Folder, vec![choice(path, "Project")]);
    let mut book = Book::default();
    book.apply(
        add(Trigger::from_input(Kind::Project, path, None)?),
        &away,
        0,
    )?;
    assert!(!book.observe(&opened, 1));
    let job = book.take_scans().pop().unwrap();
    assert_eq!(
        book.finish_scan(&job, Err("busy".into()), &opened),
        ScanEffect::Quiet
    );
    assert!(!book.observe(&opened, 2));
    assert!(book.take_scans().is_empty());
    book.apply(Change::Apply(1, Action::Recheck), &opened, 3)?;
    assert_eq!(complete(&mut book, &opened)?, ScanEffect::Alert);
    fs::write(&note, [0xff])?;
    book.apply(Change::Apply(1, Action::Recheck), &opened, 4)?;
    assert_eq!(complete(&mut book, &opened)?, ScanEffect::Quiet);
    assert_eq!(book.rules[&1].state, State::Alert);
    book.apply(Change::Apply(1, Action::Snooze(10)), &opened, 5)?;
    assert!(!book.observe(&opened, 604));
    assert!(!book.observe(&away, 605));
    assert!(book.take_scans().is_empty());
    fs::write(&note, "- [x] check")?;
    assert!(!book.observe(&opened, 606));
    assert_eq!(complete(&mut book, &opened)?, ScanEffect::Save);
    assert_eq!(book.rules[&1].state, State::Armed);
    Ok(())
}

#[test]
fn a_rollback_can_edit_legacy_reminders_without_overwriting_new_reviews() -> Result<()> {
    let dir = fixture()?;
    let file = dir.path().join("reminders.json");
    let old = r#"{"version":1,"next":2,"rules":{"1":{"message":"one","trigger":{"kind":"network","profile":null,"name":"Studio"},"state":"armed","last_event":null}}}"#;
    fs::write(&file, old)?;
    let (mut store, mut book) = Store::open(dir.path())?;
    let drive = choice(DRIVE_A, "E:");
    let attached = live(Kind::Backup, vec![drive.clone()]);
    book.apply(add(backup(&drive, 30)?), &attached, 2)?;
    book.apply(Change::Apply(2, Action::Verify), &attached, 3)?;
    store.save(&book)?;
    assert_eq!(fs::read_to_string(&file)?, old);
    let mut legacy: Book = serde_json::from_str(old)?;
    legacy.apply(
        add(Trigger::from_input(Kind::Network, "Office", None)?),
        &Live::new(),
        4,
    )?;
    fs::write(&file, serde_json::to_vec(&legacy)?)?;
    let (mut store, book) = Store::open(dir.path())?;
    assert_eq!(book.rules.len(), 3);
    assert_eq!(book.rules[&2].trigger.name(), "Office");
    assert_eq!(book.rules[&3].last_verified, Some(3));
    let sidecar = dir.path().join("reviews.json");
    fs::write(&sidecar, "external change")?;
    assert!(store.save(&book).is_err());
    assert_eq!(fs::read_to_string(sidecar)?, "external change");
    Ok(())
}
