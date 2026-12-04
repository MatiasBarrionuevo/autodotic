//! The notifications table (the Activity list) and kinded lifecycle notices.

use chrono::{Duration, TimeZone, Utc};
use dotic_core::notify::{Level, Notification, NotifyKind};
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap()
}

fn env() -> (Service, Arc<FakeClock>, Arc<Store>) {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    (svc, clock, store)
}

fn nt(title: &str) -> NewTask {
    NewTask {
        title: title.into(),
        notes: String::new(),
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        source: None,
        agent_policy: None,
        review_required: None,
        ticket: None,
        branch: None,
        out_of_scope: String::new(),
    }
}

fn note(task_id: i64, level: Level, title: &str) -> Notification {
    Notification {
        title: title.into(),
        body: "body".into(),
        task_id,
        kind: NotifyKind::Reminder,
        level,
    }
}

#[test]
fn quiet_is_unseen_others_seen() {
    let (svc, clock, _) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    for (i, (level, title)) in [
        (Level::Urgent, "urgent"),
        (Level::Normal, "normal"),
        (Level::Quiet, "quiet"),
        (Level::Off, "off"),
    ]
    .into_iter()
    .enumerate()
    {
        clock.set(t0() + Duration::seconds(i as i64));
        svc.record_notifications(&[note(id, level, title)]).unwrap();
    }
    let rows = svc.list_notifications(10).unwrap();
    let titles: Vec<_> = rows.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["quiet", "normal", "urgent"]);
    assert_eq!(rows[0].kind, NotifyKind::Reminder);
    assert_eq!(rows[0].level, Level::Quiet);
    assert_eq!(rows[0].task_id, Some(id));
    assert!(!rows[0].seen && rows[1].seen && rows[2].seen);
    assert_eq!(svc.unseen_notification_count().unwrap(), 1);
    svc.mark_notifications_seen().unwrap();
    assert_eq!(svc.unseen_notification_count().unwrap(), 0);
}

#[test]
fn prune_drops_only_old_rows() {
    let (svc, clock, _) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    clock.set(t0() - Duration::days(31));
    svc.record_notifications(&[note(id, Level::Normal, "old")])
        .unwrap();
    clock.set(t0() - Duration::days(1));
    svc.record_notifications(&[note(id, Level::Normal, "new")])
        .unwrap();
    clock.set(t0());
    assert_eq!(
        svc.prune_notifications(t0() - Duration::days(30)).unwrap(),
        1
    );
    let rows = svc.list_notifications(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "new");
}

#[test]
fn deleting_task_deletes_its_activity() {
    let (svc, _, _) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    svc.record_notifications(&[note(id, Level::Quiet, "x")])
        .unwrap();
    svc.delete_task(&Actor::Human, id).unwrap();
    assert!(svc.list_notifications(10).unwrap().is_empty());
    assert_eq!(svc.unseen_notification_count().unwrap(), 0);
}

#[test]
fn lifecycle_notice_keeps_kind() {
    let (svc, _, store) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    store
        .tx(|tx| ldb::push_notice(tx, id, NotifyKind::Unblocked, "b", t0()))
        .unwrap();
    let got = svc.take_lifecycle_notices().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0.id, id);
    assert_eq!(got[0].1, NotifyKind::Unblocked);
    assert_eq!(got[0].2, "b");
}

#[test]
fn new_activity_changes_fingerprint() {
    let (svc, _, _) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    let a = svc.data_fingerprint().unwrap();
    svc.record_notifications(&[note(id, Level::Quiet, "x")])
        .unwrap();
    let b = svc.data_fingerprint().unwrap();
    assert_ne!(a, b);
    svc.mark_notifications_seen().unwrap();
    let c = svc.data_fingerprint().unwrap();
    assert_ne!(b, c);
}

#[test]
fn record_skips_deleted_task() {
    let (svc, _, _) = env();
    let keep = svc.create_task(&Actor::Human, nt("keep")).unwrap().id;
    let gone = svc.create_task(&Actor::Human, nt("gone")).unwrap().id;
    svc.delete_task(&Actor::Human, gone).unwrap();
    svc.record_notifications(&[
        note(gone, Level::Quiet, "lost"),
        note(keep, Level::Quiet, "kept"),
    ])
    .unwrap();
    let rows = svc.list_notifications(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "kept");
}

#[test]
fn list_skips_unparseable_rows() {
    let (svc, _, store) = env();
    let id = svc.create_task(&Actor::Human, nt("t")).unwrap().id;
    svc.record_notifications(&[note(id, Level::Normal, "good")])
        .unwrap();
    store
        .tx(|tx| {
            for (kind, level) in [("bogus", "normal"), ("reminder", "loud")] {
                tx.execute(
                    "INSERT INTO notifications (task_id, kind, level, title, body, created_at, seen_at) \
                     SELECT task_id, ?1, ?2, 'bad', body, created_at, seen_at FROM notifications \
                     WHERE title = 'good'",
                    [kind, level],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let rows = svc.list_notifications(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "good");
}
