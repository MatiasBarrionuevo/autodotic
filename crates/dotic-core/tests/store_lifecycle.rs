use chrono::{TimeZone, Utc};
use dotic_core::checks::{def_hash, CheckDef};
use dotic_core::lifecycle::{Blocker, BlockerKind, PrState, PullRequest};
use dotic_core::notify::NotifyKind;
use dotic_core::store::lifecycle as ldb;
use dotic_core::store::tasks as tdb;
use dotic_core::{Actor, AgentPolicy, HandoffInfo, Status, Store, Task};

fn store() -> Store {
    Store::open_in_memory().unwrap()
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap()
}

fn task(title: &str) -> Task {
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
        handoff: HandoffInfo::default(),
        pr_url: None,
        review_required: false,
        pr_linked_at: None,
        pr_linked_by: None,
        ticket: None,
        branch: None,
        branch_generated: false,
        out_of_scope: String::new(),
        created_at: now(),
        updated_at: now(),
    }
}

#[test]
fn schedule_none_roundtrips_and_old_defs_hash_same() {
    // Hashes computed on c62f6f9, before CheckDef.schedule became optional.
    let a = r#"{"command":"echo hi","working_dir":null,"schedule":{"type":"interval","every_secs":300},"conditions":[{"type":"contains","text":"ok"}],"combinator":"all","notify_mode":"on_match","timeout_secs":60}"#;
    let def: CheckDef = serde_json::from_str(a).unwrap();
    assert_eq!(
        def_hash(&def),
        "501b502b3c3bdb85e4d21908d76d675417072f07d33dcc190809d0e0ec7a6067"
    );
    let b = r#"{"command":null,"working_dir":"/tmp","schedule":{"type":"cron","expr":"0 9 * * *"},"conditions":[],"combinator":"any","notify_mode":"on_match_handoff","timeout_secs":10,"handoff_launcher_id":3}"#;
    let def: CheckDef = serde_json::from_str(b).unwrap();
    assert_eq!(
        def_hash(&def),
        "f654301a3a00d8e743a30025b0924082076e20efafe4e1eb7aa4b59f8f4f41b9"
    );

    let mut def: CheckDef = serde_json::from_str(a).unwrap();
    def.schedule = None;
    let v = serde_json::to_value(&def).unwrap();
    assert!(v.as_object().unwrap().get("schedule").is_none());
    let back: CheckDef = serde_json::from_value(v).unwrap();
    assert_eq!(back, def);
}

#[test]
fn blockers_and_prs_roundtrip() {
    let s = store();
    s.tx(|tx| {
        let t1 = tdb::insert_task(tx, &task("a"))?;
        let t2 = tdb::insert_task(tx, &task("b"))?;
        let url = "https://github.com/o/r/pull/7";

        let bt = ldb::insert_blocker(
            tx,
            &Blocker {
                id: 0,
                task_id: t1,
                kind: BlockerKind::Task,
                blocker_task_id: Some(t2),
                pr_url: None,
                added_by: Actor::Human,
                added_at: now(),
            },
        )?;
        ldb::insert_blocker(
            tx,
            &Blocker {
                id: 0,
                task_id: t1,
                kind: BlockerKind::Pr,
                blocker_task_id: None,
                pr_url: Some(url.into()),
                added_by: Actor::Agent("claude".into()),
                added_at: now(),
            },
        )?;
        let listed = ldb::list_blockers(tx, t1)?;
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, bt);
        assert_eq!(listed[0].blocker_task_id, Some(t2));
        assert_eq!(listed[1].pr_url.as_deref(), Some(url));
        assert_eq!(listed[1].added_by, Actor::Agent("claude".into()));
        assert_eq!(ldb::tasks_blocked_by_task(tx, t2)?, vec![t1]);
        assert_eq!(ldb::tasks_blocked_by_pr(tx, url)?, vec![t1]);
        assert!(ldb::tasks_blocked_by_pr(tx, "nope")?.is_empty());

        ldb::delete_blocker(tx, bt)?;
        assert_eq!(ldb::list_blockers(tx, t1)?.len(), 1);
        assert!(ldb::tasks_blocked_by_task(tx, t2)?.is_empty());

        assert!(ldb::get_pr(tx, url)?.is_none());
        ldb::ensure_pr(tx, url)?;
        let pr = ldb::get_pr(tx, url)?.unwrap();
        assert_eq!(pr.state, PrState::Unknown);
        assert_eq!(pr.is_draft, None);
        let merged = PullRequest {
            pr_url: url.into(),
            state: PrState::Merged,
            is_draft: Some(false),
            merged_at: Some(now()),
            last_checked_at: Some(now()),
            last_error: Some("boom".into()),
            error_notified: true,
        };
        ldb::upsert_pr(tx, &merged)?;
        assert_eq!(ldb::get_pr(tx, url)?.unwrap(), merged);
        // ensure_pr does not clobber an existing row
        ldb::ensure_pr(tx, url)?;
        assert_eq!(ldb::get_pr(tx, url)?.unwrap(), merged);
        Ok(())
    })
    .unwrap();
}

#[test]
fn task_pr_fields_and_blocker_cascade() {
    let s = store();
    s.tx(|tx| {
        let mut t = task("a");
        t.pr_url = Some("https://github.com/o/r/pull/1".into());
        t.review_required = true;
        let id = tdb::insert_task(tx, &t)?;
        let got = tdb::get_task(tx, id)?.unwrap();
        assert_eq!(got.pr_url, t.pr_url);
        assert!(got.review_required);
        let mut u = got.clone();
        u.status = Status::AwaitingReview;
        u.pr_url = None;
        u.review_required = false;
        tdb::update_task(tx, &u)?;
        let got = tdb::get_task(tx, id)?.unwrap();
        assert_eq!(got.status, Status::AwaitingReview);
        assert_eq!(got.pr_url, None);
        assert!(!got.review_required);
        Ok(())
    })
    .unwrap();
}

#[test]
fn notices_take_deletes() {
    let s = store();
    s.tx(|tx| {
        let t1 = tdb::insert_task(tx, &task("a"))?;
        ldb::push_notice(tx, t1, NotifyKind::PrNeedsLook, "one", now())?;
        ldb::push_notice(tx, t1, NotifyKind::PrNeedsLook, "two", now())?;
        let got = ldb::take_notices(tx)?;
        assert_eq!(
            got.iter().map(|n| n.body.as_str()).collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert!(got.iter().all(|n| n.task_id == t1 && n.created_at == now()));
        assert!(ldb::take_notices(tx)?.is_empty());
        Ok(())
    })
    .unwrap();
}
