use chrono::{TimeZone, Utc};
use dotic_core::proposals::*;
use dotic_core::service::TaskPatch;
use dotic_core::*;
use serde_json::json;
use std::collections::BTreeMap;

fn task() -> Task {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    Task {
        id: 1,
        title: "write docs".into(),
        notes: "old notes".into(),
        status: Status::Open,
        agent_policy: AgentPolicy::HumanOnly,
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        created_by: Actor::Human,
        source: None,
        claim: None,
        handoff: HandoffInfo::default(),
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

fn proposal(base: &ProposableFields) -> Proposal {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap();
    Proposal {
        id: 1,
        task_id: 1,
        agent: "claude".into(),
        changes: BTreeMap::new(),
        base_snapshot: base.clone(),
        version: 1,
        state: ProposalState::Open,
        reason: None,
        created_at: t0,
        updated_at: t0,
        decided_at: None,
        notified: false,
    }
}

fn req(pairs: &[(ProposalField, serde_json::Value)]) -> BTreeMap<ProposalField, serde_json::Value> {
    pairs.iter().cloned().collect()
}

#[test]
fn merge_new_field_records_base() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Title, json!("new title"))]),
    );
    let c = &p.changes[&ProposalField::Title];
    assert_eq!(c.base, json!("write docs"));
    assert_eq!(c.value, json!("new title"));
    assert_eq!(p.version, 2);
}

#[test]
fn merge_same_field_keeps_base_replaces_value() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(&mut p, &cur, req(&[(ProposalField::Title, json!("one"))]));
    merge(&mut p, &cur, req(&[(ProposalField::Title, json!("two"))]));
    let c = &p.changes[&ProposalField::Title];
    assert_eq!(c.base, json!("write docs"));
    assert_eq!(c.value, json!("two"));
    assert_eq!(p.version, 3);
}

#[test]
fn merge_back_to_base_drops_field() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(&mut p, &cur, req(&[(ProposalField::Title, json!("one"))]));
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Title, json!("write docs"))]),
    );
    assert!(p.changes.is_empty());
}

#[test]
fn stale_when_untouched_field_changes() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Notes, json!("new notes"))]),
    );
    assert!(stale_fields(&p, &cur).is_empty());
    let mut t = task();
    t.title = "renamed by human".into();
    let now = ProposableFields::of(&t);
    assert_eq!(stale_fields(&p, &now), vec![ProposalField::Title]);
}

#[test]
fn merge_rebases_stale_snapshot() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Notes, json!("new notes"))]),
    );
    let mut t = task();
    t.notes = "human edited notes".into();
    t.title = "renamed by human".into();
    let now = ProposableFields::of(&t);
    // The call holds notes: notes rebases; title (not held) refreshes.
    merge(
        &mut p,
        &now,
        req(&[
            (ProposalField::Notes, json!("newer notes")),
            (ProposalField::Tags, json!(["a"])),
        ]),
    );
    assert!(stale_fields(&p, &now).is_empty());
    assert_eq!(p.base_snapshot, now);
    assert_eq!(
        p.changes[&ProposalField::Notes].base,
        json!("human edited notes")
    );
    assert_eq!(p.changes[&ProposalField::Tags].base, json!([]));
}

#[test]
fn merge_refreshes_unheld_fields_but_held_stale_absent_stays() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Notes, json!("new notes"))]),
    );
    let mut t = task();
    t.notes = "human edited notes".into();
    t.title = "renamed by human".into();
    let now = ProposableFields::of(&t);
    merge(&mut p, &now, req(&[(ProposalField::Tags, json!(["a"]))]));
    assert_eq!(stale_fields(&p, &now), vec![ProposalField::Notes]);
    assert_eq!(p.base_snapshot.title, "renamed by human");
    assert_eq!(p.base_snapshot.notes, "old notes");
    assert_eq!(p.changes[&ProposalField::Notes].base, json!("old notes"));
    assert_eq!(p.changes[&ProposalField::Tags].base, json!([]));
}

#[test]
fn stale_held_field_absent_from_call_stays_stale() {
    let mut t = task();
    t.notes = "A".into();
    let cur = ProposableFields::of(&t);
    let mut p = proposal(&cur);
    merge(
        &mut p,
        &cur,
        req(&[(ProposalField::Notes, json!("A+result"))]),
    );
    t.notes = "A+mine".into();
    let now = ProposableFields::of(&t);
    assert_eq!(stale_fields(&p, &now), vec![ProposalField::Notes]);
    merge(
        &mut p,
        &now,
        req(&[(ProposalField::Title, json!("renamed"))]),
    );
    assert_eq!(stale_fields(&p, &now), vec![ProposalField::Notes]);
    assert_eq!(p.changes[&ProposalField::Notes].base, json!("A"));
    assert_eq!(p.changes[&ProposalField::Notes].value, json!("A+result"));
    assert_eq!(p.changes[&ProposalField::Title].base, json!("write docs"));
}

#[test]
fn noop_merge_keeps_version() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(&mut p, &cur, req(&[(ProposalField::Status, json!("done"))]));
    assert_eq!(p.version, 2);
    merge(&mut p, &cur, req(&[(ProposalField::Status, json!("done"))]));
    assert_eq!(p.version, 2, "identical retry must not bump the version");
    merge(&mut p, &cur, req(&[]));
    assert_eq!(p.version, 2);
    // A stale proposal whose only stale field is held and absent: no-op too.
    let mut t = task();
    t.status = Status::InProgress;
    let now = ProposableFields::of(&t);
    merge(&mut p, &now, req(&[]));
    assert_eq!(p.version, 2);
    // A real change still bumps.
    merge(&mut p, &cur, req(&[(ProposalField::Title, json!("x"))]));
    assert_eq!(p.version, 3);
}

#[test]
fn to_patch_fails_closed_on_bad_value() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    merge(&mut p, &cur, req(&[(ProposalField::Title, json!("t"))]));
    p.changes.insert(
        ProposalField::DueAt,
        FieldChange {
            base: json!(null),
            value: json!("not a date"),
        },
    );
    match to_patch(&p) {
        Err(Error::Invalid(m)) => assert!(m.contains("due_at"), "{m}"),
        other => panic!("expected Invalid, got {other:?}"),
    }
}

#[test]
fn to_patch_roundtrip() {
    let cur = ProposableFields::of(&task());
    let mut p = proposal(&cur);
    let due = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let r = req(&[
        (ProposalField::Title, json!("t")),
        (ProposalField::Notes, json!("n")),
        (
            ProposalField::DueAt,
            serde_json::to_value(Some(due)).unwrap(),
        ),
        (ProposalField::RemindAt, json!(null)),
        (ProposalField::Project, json!("proj")),
        (ProposalField::Tags, json!(["x", "y"])),
        (ProposalField::Status, json!("in_progress")),
    ]);
    // remind_at is already null, so merge would drop it; set a base first.
    let mut t = task();
    t.remind_at = Some(due);
    let cur2 = ProposableFields::of(&t);
    p.base_snapshot = cur2.clone();
    merge(&mut p, &cur2, r.clone());
    assert_eq!(p.changes.len(), 7);
    let patch = to_patch(&p).unwrap();
    assert_eq!(patch.due_at, Some(Some(due)));
    assert_eq!(patch.remind_at, Some(None));
    assert_eq!(patch.status, Some(Status::InProgress));
    assert_eq!(requested_changes(&patch), r);
    let values: BTreeMap<_, _> = p
        .changes
        .iter()
        .map(|(k, c)| (*k, c.value.clone()))
        .collect();
    assert_eq!(requested_changes(&patch), values);
}

#[test]
fn requested_changes_ignores_source_and_policy() {
    let patch = TaskPatch {
        agent_policy: Some(AgentPolicy::AgentOk),
        source: Some(SourceContext::default()),
        ..Default::default()
    };
    assert!(requested_changes(&patch).is_empty());
}

#[test]
fn same_values_ignores_bases() {
    let cur = ProposableFields::of(&task());
    let mut a = proposal(&cur);
    let mut b = proposal(&cur);
    merge(&mut a, &cur, req(&[(ProposalField::Title, json!("x"))]));
    merge(&mut b, &cur, req(&[(ProposalField::Title, json!("x"))]));
    b.changes.get_mut(&ProposalField::Title).unwrap().base = json!("other");
    assert!(same_values(&a, &b));
    merge(&mut b, &cur, req(&[(ProposalField::Title, json!("y"))]));
    assert!(!same_values(&a, &b));
}
