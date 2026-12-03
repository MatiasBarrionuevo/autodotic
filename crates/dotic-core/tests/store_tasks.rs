use chrono::{Duration, TimeZone, Utc};
use dotic_core::store::tasks::*;
use dotic_core::*;

fn base(title: &str) -> Task {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    Task {
        id: 0,
        title: title.into(),
        notes: String::new(),
        status: Status::Open,
        agent_policy: AgentPolicy::HumanOnly,
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        created_by: Actor::Human,
        source: None,
        claim: None,
        handoff: Default::default(),
        pr_url: None,
        review_required: false,
        pr_linked_at: None,
        pr_linked_by: None,
        ticket: None,
        branch: None,
        branch_generated: false,
        out_of_scope: String::new(),
        created_at: t0,
        updated_at: t0,
    }
}

#[test]
fn migrations_apply_on_fresh_db() {
    Store::open_in_memory().unwrap();
}

#[test]
fn store_is_send_sync() {
    fn assert<T: Send + Sync>() {}
    assert::<Store>();
}

#[test]
fn fake_clock_advances() {
    let t0 = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    let c = FakeClock::new(t0);
    c.advance(Duration::hours(2));
    assert_eq!(c.now(), t0 + Duration::hours(2));
    c.set(t0);
    assert_eq!(c.now(), t0);
}

#[test]
fn task_roundtrip_preserves_all_fields() {
    let store = Store::open_in_memory().unwrap();
    let mut t = base("write tests");
    t.notes = "some notes".into();
    t.agent_policy = AgentPolicy::AgentOk;
    t.status = Status::InProgress;
    t.due_at = Some(t.created_at + Duration::days(1));
    t.remind_at = Some(t.created_at + Duration::hours(3));
    t.project = Some("auto-dotic".into());
    t.tags = vec!["a".into(), "b".into()];
    t.created_by = Actor::Agent("cc".into());
    t.source = Some(SourceContext {
        repo_path: Some("~/x".into()),
        ..Default::default()
    });
    t.claim = Some(Claim {
        agent: "cc".into(),
        claimed_at: t.created_at,
        lease_expires_at: t.created_at + Duration::hours(2),
    });
    let id = store.tx(|tx| insert_task(tx, &t)).unwrap();
    t.id = id;
    let got = store.tx(|tx| get_task(tx, id)).unwrap();
    assert_eq!(got, Some(t.clone()));

    t.title = "renamed".into();
    t.claim = None;
    store.tx(|tx| update_task(tx, &t)).unwrap();
    assert_eq!(store.tx(|tx| get_task(tx, id)).unwrap(), Some(t));

    store.tx(|tx| delete_task(tx, id)).unwrap();
    assert_eq!(store.tx(|tx| get_task(tx, id)).unwrap(), None);
    assert!(matches!(
        store.tx(|tx| delete_task(tx, id)),
        Err(Error::NotFound)
    ));
}

#[test]
fn list_filters_by_status_policy_and_claimed_by() {
    let store = Store::open_in_memory().unwrap();
    let mut a = base("a");
    let mut b = base("b");
    b.status = Status::InProgress;
    b.agent_policy = AgentPolicy::AgentOk;
    b.claim = Some(Claim {
        agent: "cc".into(),
        claimed_at: b.created_at,
        lease_expires_at: b.created_at + Duration::hours(2),
    });
    let mut c = base("c");
    c.status = Status::Done;
    c.agent_policy = AgentPolicy::AgentOk;
    a.project = Some("p".into());
    store
        .tx(|tx| {
            insert_task(tx, &a)?;
            insert_task(tx, &b)?;
            insert_task(tx, &c)?;
            Ok(())
        })
        .unwrap();
    let list = |f: TaskFilter| store.tx(|tx| list_tasks(tx, &f)).unwrap();
    assert_eq!(list(TaskFilter::default()).len(), 3);
    let f = TaskFilter {
        status: Some(vec![Status::Open, Status::InProgress]),
        ..Default::default()
    };
    assert_eq!(list(f).len(), 2);
    let f = TaskFilter {
        policy: Some(AgentPolicy::AgentOk),
        ..Default::default()
    };
    assert_eq!(list(f).len(), 2);
    let f = TaskFilter {
        claimed_by: Some("cc".into()),
        ..Default::default()
    };
    let r = list(f);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].title, "b");
    let f = TaskFilter {
        project: Some("p".into()),
        ..Default::default()
    };
    assert_eq!(list(f)[0].title, "a");
}

#[test]
fn activity_is_listed_in_insertion_order() {
    let store = Store::open_in_memory().unwrap();
    let t = base("t");
    let id = store.tx(|tx| insert_task(tx, &t)).unwrap();
    let at = t.created_at;
    store
        .tx(|tx| {
            for (i, action) in ["create", "update", "done"].iter().enumerate() {
                insert_activity(
                    tx,
                    &ActivityEntry {
                        id: 0,
                        task_id: Some(id),
                        actor: if i == 1 {
                            Actor::Agent("cc".into())
                        } else {
                            Actor::Human
                        },
                        action: action.to_string(),
                        before: None,
                        after: Some(serde_json::json!({"i": i})),
                        at,
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
    let got = store.tx(|tx| list_activity(tx, id)).unwrap();
    let actions: Vec<_> = got.iter().map(|a| a.action.as_str()).collect();
    assert_eq!(actions, ["create", "update", "done"]);
    assert_eq!(got[1].actor, Actor::Agent("cc".into()));
    assert_eq!(got[2].after, Some(serde_json::json!({"i": 2})));
}

#[test]
fn comments_roundtrip_and_cascade() {
    let store = Store::open_in_memory().unwrap();
    let t = base("t");
    let id = store.tx(|tx| insert_task(tx, &t)).unwrap();
    store
        .tx(|tx| {
            insert_comment(
                tx,
                &Comment {
                    id: 0,
                    task_id: id,
                    author: Actor::Human,
                    text: "hi".into(),
                    created_at: t.created_at,
                },
            )
        })
        .unwrap();
    assert_eq!(store.tx(|tx| list_comments(tx, id)).unwrap().len(), 1);
    store.tx(|tx| delete_task(tx, id)).unwrap();
    assert_eq!(store.tx(|tx| list_comments(tx, id)).unwrap().len(), 0);
}

#[test]
fn update_task_never_rewrites_provenance() {
    let store = Store::open_in_memory().unwrap();
    let id = store.tx(|tx| insert_task(tx, &base("t"))).unwrap();
    store
        .tx(|tx| {
            let mut t = get_task(tx, id)?.unwrap();
            t.created_by = Actor::Agent("evil".into());
            t.created_at += Duration::days(9);
            t.title = "changed".into();
            update_task(tx, &t)
        })
        .unwrap();
    let t = store.tx(|tx| get_task(tx, id)).unwrap().unwrap();
    assert_eq!(t.title, "changed");
    assert_eq!(t.created_by, Actor::Human);
    assert_eq!(t.created_at, base("t").created_at);
}

#[test]
fn system_actor_roundtrips_through_activity() {
    let store = Store::open_in_memory().unwrap();
    let at = chrono::Utc::now();
    store
        .tx(|tx| {
            dotic_core::store::tasks::insert_activity(
                tx,
                &ActivityEntry {
                    id: 0,
                    task_id: Some(99),
                    actor: Actor::System,
                    action: "reminder_fired".into(),
                    before: None,
                    after: None,
                    at,
                },
            )?;
            let got = dotic_core::store::tasks::list_activity(tx, 99)?;
            assert_eq!(got.last().unwrap().actor, Actor::System);
            Ok(())
        })
        .unwrap();
    assert_eq!(Actor::System.to_string(), "system");
}

#[test]
fn roundtrips_task_fields() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let mut t = base("fields");
            t.ticket = Some("ABC-12".into());
            t.branch = Some("me/ABC-12_fields".into());
            t.branch_generated = true;
            t.out_of_scope = "the billing module".into();
            let id = insert_task(tx, &t)?;
            let got = get_task(tx, id)?.unwrap();
            assert_eq!(got.ticket.as_deref(), Some("ABC-12"));
            assert_eq!(got.branch.as_deref(), Some("me/ABC-12_fields"));
            assert!(got.branch_generated);
            assert_eq!(got.out_of_scope, "the billing module");

            let mut upd = got.clone();
            upd.ticket = None;
            upd.branch = Some("me/other".into());
            upd.branch_generated = false;
            upd.out_of_scope = String::new();
            update_task(tx, &upd)?;
            assert_eq!(get_task(tx, id)?.unwrap(), upd);

            // branch_holder: another task holds it; itself and cancelled ones don't count.
            let b = "me/shared";
            let holder = {
                let mut h = base("holder");
                h.branch = Some(b.into());
                insert_task(tx, &h)?
            };
            assert_eq!(branch_holder(tx, b, id)?, Some(holder));
            assert_eq!(branch_holder(tx, b, holder)?, None);
            let mut h = get_task(tx, holder)?.unwrap();
            h.status = Status::Cancelled;
            update_task(tx, &h)?;
            assert_eq!(branch_holder(tx, b, id)?, None);
            Ok(())
        })
        .unwrap();
}
