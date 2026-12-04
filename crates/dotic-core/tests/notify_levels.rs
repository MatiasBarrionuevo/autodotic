use std::collections::BTreeMap;

use dotic_core::notify::{Level, Levels, NotifyKind};

#[test]
fn defaults_match_spec() {
    use Level::*;
    let got = NotifyKind::ALL.map(|k| (k.key(), k.default_level()));
    let want = [
        ("reminder", Urgent),
        ("due_passed", Urgent),
        ("check_approval", Normal),
        ("edit_approval", Normal),
        ("check_alert", Normal),
        ("check_ok", Quiet),
        ("done_by_check", Quiet),
        ("handed_off", Quiet),
        ("agent_completed", Normal),
        ("agent_incomplete", Normal),
        ("launch_failed", Urgent),
        ("workspace_kept", Normal),
        ("unblocked", Normal),
        ("blocker_abandoned", Normal),
        ("ready_for_review", Normal),
        ("pr_merged", Quiet),
        ("pr_closed", Normal),
        ("pr_needs_look", Normal),
        ("pr_check_failed", Quiet),
    ];
    assert_eq!(got, want);
}

#[test]
fn keys_round_trip() {
    for k in NotifyKind::ALL {
        assert_eq!(NotifyKind::parse(k.key()), Some(k));
    }
    for l in [Level::Urgent, Level::Normal, Level::Quiet, Level::Off] {
        assert_eq!(Level::parse(l.key()), Some(l));
    }
    assert_eq!(NotifyKind::parse("nope"), None);
    assert_eq!(Level::parse("loud"), None);
}

#[test]
fn from_map_overrides_and_ignores_junk() {
    let map: BTreeMap<String, String> = [
        ("launch_failed", "quiet"),
        ("reminder", "loud"),
        ("nope", "urgent"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let levels = Levels::from_map(&map);
    assert_eq!(levels.get(NotifyKind::LaunchFailed), Level::Quiet);
    assert_eq!(levels.get(NotifyKind::Reminder), Level::Urgent);
    for k in NotifyKind::ALL {
        if k != NotifyKind::LaunchFailed {
            assert_eq!(levels.get(k), k.default_level());
        }
    }
}

#[test]
fn all_sets_every_kind() {
    let levels = Levels::all(Level::Off);
    for k in NotifyKind::ALL {
        assert_eq!(levels.get(k), Level::Off);
    }
}
