use chrono::{Duration, TimeZone, Utc};
use dotic_core::checks::{
    alert_decision, def_hash, AlertDecision, ApprovalState, Check, CheckDef, NotifyMode, RunOutput,
    StopReason,
};
use dotic_core::launchers::{
    expand_command, validate_command, LaunchRun, LaunchTrigger, DEFAULT_LAUNCH_TIMEOUT_SECS,
};
use dotic_core::store::{checks as cdb, launchers as ldb, tasks as tdb};
use dotic_core::*;

/// Hash of the JSON in `old_check_def_hash_is_unchanged`, computed on the
/// commit before `handoff_launcher_id` existed.
const V1_HASH: &str = "2cea39860df8ec54c17469f9494ec35a5aa5ff46fe1943e46bbffd64b15ad0c3";

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 9, 0, 0).unwrap()
}

fn base_task() -> Task {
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
        handoff: HandoffInfo::default(),
        created_at: t0(),
        updated_at: t0(),
    }
}

#[test]
fn old_check_def_hash_is_unchanged() {
    // A v1 definition serialized before this change must hash identically.
    let def: CheckDef = serde_json::from_str(
        r#"{"command":"echo hi","working_dir":null,
      "schedule":{"type":"interval","every_secs":300},"conditions":[],"combinator":"all",
      "notify_mode":"on_match","timeout_secs":60}"#,
    )
    .unwrap();
    assert_eq!(def.handoff_launcher_id, None);
    assert!(!serde_json::to_string(&def).unwrap().contains("handoff"));
    assert_eq!(def_hash(&def), V1_HASH);
}

#[test]
fn migration_seeds_two_disabled_launchers() {
    let store = Store::open_in_memory().unwrap();
    let ls = store.tx(ldb::list_launchers).unwrap();
    assert_eq!(
        ls.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["read-only", "git + gh"]
    );
    assert!(ls
        .iter()
        .all(|l| !l.enabled && !l.is_default && l.timeout_secs == DEFAULT_LAUNCH_TIMEOUT_SECS));
    assert_eq!(DEFAULT_LAUNCH_TIMEOUT_SECS, 1800);
    assert!(ls.iter().all(|l| l.command.contains("{id}")));
}

#[test]
fn expand_replaces_only_exact_id_token() {
    assert_eq!(
        expand_command("x {id} y {id} {ids} {ID} {{id}}", 42),
        "x 42 y 42 {ids} {ID} {42}"
    );
}

#[test]
fn validate_command_requires_id() {
    assert!(validate_command("claude -p 'task #{id}'").is_ok());
    assert!(matches!(
        validate_command("claude -p hi"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(validate_command("   "), Err(Error::Invalid(_))));
}

#[test]
fn on_match_handoff_alerts_like_on_match() {
    use AlertDecision::*;
    let m = NotifyMode::OnMatchHandoff;
    assert_eq!(alert_decision(m, None, true), Notify);
    assert_eq!(alert_decision(m, Some(false), true), Notify);
    assert_eq!(alert_decision(m, Some(true), true), Silent);
    assert_eq!(alert_decision(m, Some(true), false), Recovered);
    assert_eq!(alert_decision(m, Some(false), false), Silent);
    assert_eq!(alert_decision(m, None, false), Silent);
}

fn handoff_def(mode: NotifyMode, command: Option<&str>, launcher: Option<i64>) -> CheckDef {
    CheckDef {
        command: command.map(Into::into),
        working_dir: None,
        schedule: checks::Schedule::Interval { every_secs: 300 },
        conditions: vec![],
        combinator: checks::Combinator::All,
        notify_mode: mode,
        timeout_secs: 60,
        handoff_launcher_id: launcher,
    }
}

#[test]
fn validate_enforces_handoff_launcher_rules() {
    use NotifyMode::*;
    assert!(checks::validate(&handoff_def(OnMatchHandoff, Some("true"), Some(1))).is_ok());
    assert!(checks::validate(&handoff_def(OnMatchHandoff, None, Some(1))).is_err());
    assert!(checks::validate(&handoff_def(OnMatchHandoff, Some("true"), None)).is_err());
    assert!(checks::validate(&handoff_def(OnMatch, Some("true"), Some(1))).is_err());
    assert!(checks::validate(&handoff_def(Always, Some("true"), None)).is_ok());
}

#[test]
fn task_and_check_new_fields_roundtrip() {
    let store = Store::open_in_memory().unwrap();
    let mut task = base_task();
    task.handoff = HandoffInfo {
        at: Some(t0() + Duration::hours(1)),
        launcher_id: Some(1),
        state: HandoffState::Scheduled,
        handed_off_at: Some(t0() + Duration::minutes(5)),
    };
    let (tid, cid) = store
        .tx(|tx| {
            let tid = tdb::insert_task(tx, &task)?;
            let check = Check {
                id: 0,
                task_id: tid,
                def: handoff_def(NotifyMode::OnMatchHandoff, Some("true"), Some(1)),
                approval: ApprovalState::Pending,
                approved_hash: None,
                approved_at: None,
                proposed_by: Actor::Human,
                paused: false,
                last_match: None,
                next_run_at: None,
                stopped_reason: Some(StopReason::HandedOff),
                run_requested: true,
            };
            Ok((tid, cdb::insert_check(tx, &check)?))
        })
        .unwrap();
    store
        .tx(|tx| {
            task.id = tid;
            assert_eq!(tdb::get_task(tx, tid)?.unwrap(), task);
            let c = cdb::get_check(tx, cid)?.unwrap();
            assert_eq!(c.stopped_reason, Some(StopReason::HandedOff));
            assert!(c.run_requested);
            assert_eq!(c.def.handoff_launcher_id, Some(1));
            // update path writes the new columns too
            let mut c2 = c.clone();
            c2.stopped_reason = Some(StopReason::Cancelled);
            c2.run_requested = false;
            cdb::update_check(tx, &c2)?;
            assert_eq!(cdb::get_check(tx, cid)?.unwrap(), c2);
            let mut t2 = task.clone();
            t2.handoff = HandoffInfo::default();
            tdb::update_task(tx, &t2)?;
            assert_eq!(
                tdb::get_task(tx, tid)?.unwrap().handoff,
                HandoffInfo::default()
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn launch_run_roundtrip_and_interrupt_marking() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let tid = tdb::insert_task(tx, &base_task())?;
            let run = LaunchRun {
                id: 0,
                task_id: tid,
                launcher_id: Some(1),
                launcher_name: "read-only".into(),
                command: "claude -p 7".into(),
                trigger: LaunchTrigger::CheckMatch,
                started_at: t0(),
                ended_at: None,
                output: None,
                interrupted: false,
            };
            let id = ldb::insert_launch_run(tx, &run)?;
            let got = ldb::list_launch_runs(tx, tid, 10)?;
            assert_eq!(got, vec![LaunchRun { id, ..run.clone() }]);

            let now = t0() + Duration::minutes(3);
            let marked = ldb::mark_unfinished_interrupted(tx, now)?;
            assert_eq!(marked.len(), 1);
            assert!(marked[0].interrupted);
            assert_eq!(marked[0].ended_at, Some(now));
            assert!(ldb::mark_unfinished_interrupted(tx, now)?.is_empty());

            let id2 = ldb::insert_launch_run(
                tx,
                &LaunchRun {
                    trigger: LaunchTrigger::Manual,
                    ..run
                },
            )?;
            let out = RunOutput {
                exit_code: Some(0),
                stdout: "ok".into(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            };
            ldb::finish_launch_run(tx, id2, now, &out)?;
            let got = ldb::list_launch_runs(tx, tid, 10)?;
            assert_eq!(got[0].id, id2);
            assert_eq!(got[0].output, Some(out));
            assert_eq!(got[0].ended_at, Some(now));
            assert!(!got[0].interrupted);
            assert!(ldb::mark_unfinished_interrupted(tx, now)?.is_empty());
            Ok(())
        })
        .unwrap();
}
