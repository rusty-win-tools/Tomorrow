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
