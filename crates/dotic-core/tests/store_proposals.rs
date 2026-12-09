use chrono::{TimeZone, Utc};
use dotic_core::proposals::*;
use dotic_core::store::proposals::*;
use dotic_core::store::tasks::{delete_task, insert_task};
use dotic_core::*;
use serde_json::json;
use std::collections::BTreeMap;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap()
}

fn task() -> Task {
    Task {
        id: 0,
        title: "t".into(),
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
        created_at: t0(),
        updated_at: t0(),
    }
}

fn proposal(task_id: i64, agent: &str) -> Proposal {
    let t = Task {
        id: task_id,
        ..task()
    };
    let mut changes = BTreeMap::new();
    changes.insert(
        ProposalField::Title,
        FieldChange {
            base: json!("t"),
            value: json!("new"),
        },
    );
    Proposal {
        id: 0,
        task_id,
        agent: agent.into(),
        changes,
        base_snapshot: ProposableFields::of(&t),
        version: 1,
        state: ProposalState::Open,
        reason: None,
        created_at: t0(),
        updated_at: t0(),
        decided_at: None,
        notified: false,
    }
}

fn setup() -> (Store, i64) {
    let store = Store::open_in_memory().unwrap();
    let id = store.tx(|tx| insert_task(tx, &task())).unwrap();
    (store, id)
}

#[test]
fn insert_get_roundtrip() {
    let (store, tid) = setup();
    let mut p = proposal(tid, "cc");
    p.reason = Some("why".into());
    p.version = 3;
    p.decided_at = Some(t0());
    let id = store.tx(|tx| insert_proposal(tx, &p)).unwrap();
    p.id = id;
    let got = store.tx(|tx| get_proposal(tx, id)).unwrap();
    assert_eq!(got, Some(p));
    assert_eq!(store.tx(|tx| get_proposal(tx, id + 1)).unwrap(), None);
}

#[test]
fn update_persists_and_missing_is_not_found() {
    let (store, tid) = setup();
    let mut p = proposal(tid, "cc");
    p.id = store.tx(|tx| insert_proposal(tx, &p)).unwrap();
    p.state = ProposalState::Rejected;
    p.version = 2;
    p.decided_at = Some(t0());
    store.tx(|tx| update_proposal(tx, &p)).unwrap();
    assert_eq!(
        store.tx(|tx| get_proposal(tx, p.id)).unwrap(),
        Some(p.clone())
    );
    p.id = 999;
    assert!(matches!(
        store.tx(|tx| update_proposal(tx, &p)),
        Err(Error::NotFound)
    ));
}

#[test]
fn second_open_for_same_task_agent_violates_unique() {
    let (store, tid) = setup();
    store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "cc")))
        .unwrap();
    let r = store.tx(|tx| insert_proposal(tx, &proposal(tid, "cc")));
    assert!(matches!(r, Err(Error::Db(_))));
    // a different agent is fine
    store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "other")))
        .unwrap();
}

#[test]
fn closed_proposal_allows_new_open() {
    let (store, tid) = setup();
    let mut p = proposal(tid, "cc");
    p.state = ProposalState::Withdrawn;
    store.tx(|tx| insert_proposal(tx, &p)).unwrap();
    let open = store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "cc")))
        .unwrap();
    let got = store.tx(|tx| get_open(tx, tid, "cc")).unwrap().unwrap();
    assert_eq!(got.id, open);
    assert_eq!(store.tx(|tx| get_open(tx, tid, "nobody")).unwrap(), None);
}

#[test]
fn take_open_unnotified_returns_once() {
    let (store, tid) = setup();
    let mut closed = proposal(tid, "x");
    closed.state = ProposalState::Rejected;
    store.tx(|tx| insert_proposal(tx, &closed)).unwrap();
    let id = store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "cc")))
        .unwrap();
    let first = store.tx(take_open_unnotified).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, id);
    assert!(first[0].notified);
    assert!(store.tx(take_open_unnotified).unwrap().is_empty());
    assert!(
        store
            .tx(|tx| get_proposal(tx, id))
            .unwrap()
            .unwrap()
            .notified
    );
}

#[test]
fn list_open_orders_oldest_first_and_filters() {
    let (store, tid) = setup();
    let tid2 = store.tx(|tx| insert_task(tx, &task())).unwrap();
    let mut late = proposal(tid, "a");
    late.created_at = t0() + chrono::Duration::hours(2);
    let early = proposal(tid2, "b");
    let mut done = proposal(tid, "c");
    done.state = ProposalState::Approved;
    let late_id = store.tx(|tx| insert_proposal(tx, &late)).unwrap();
    let early_id = store.tx(|tx| insert_proposal(tx, &early)).unwrap();
    store.tx(|tx| insert_proposal(tx, &done)).unwrap();
    let ids: Vec<i64> = store.tx(list_open).unwrap().iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![early_id, late_id]);
    let for_task: Vec<i64> = store
        .tx(|tx| list_open_for_task(tx, tid))
        .unwrap()
        .iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(for_task, vec![late_id]);
}

#[test]
fn last_decided_picks_newest_decision() {
    let (store, tid) = setup();
    let mut a = proposal(tid, "cc");
    a.state = ProposalState::Rejected;
    a.decided_at = Some(t0() + chrono::Duration::hours(1));
    let mut b = proposal(tid, "cc");
    b.state = ProposalState::Approved;
    b.decided_at = Some(t0() + chrono::Duration::hours(3));
    let mut c = proposal(tid, "cc");
    c.state = ProposalState::Withdrawn;
    c.decided_at = Some(t0() + chrono::Duration::hours(9));
    store.tx(|tx| insert_proposal(tx, &a)).unwrap();
    let bid = store.tx(|tx| insert_proposal(tx, &b)).unwrap();
    store.tx(|tx| insert_proposal(tx, &c)).unwrap();
    store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "cc")))
        .unwrap(); // open: ignored
    let got = store.tx(|tx| last_decided(tx, tid, "cc")).unwrap().unwrap();
    assert_eq!(got.id, bid);
    assert_eq!(store.tx(|tx| last_decided(tx, tid, "zz")).unwrap(), None);
}

#[test]
fn task_delete_cascades() {
    let (store, tid) = setup();
    let id = store
        .tx(|tx| insert_proposal(tx, &proposal(tid, "cc")))
        .unwrap();
    store.tx(|tx| delete_task(tx, tid)).unwrap();
    assert_eq!(store.tx(|tx| get_proposal(tx, id)).unwrap(), None);
}
