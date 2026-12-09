use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::launchers::LaunchTrigger;
use dotic_core::service::*;
use dotic_core::store::{checks as cdb, launchers as ldb};
use dotic_core::*;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    /// The enabled default launcher, command `run {id}`.
    l: i64,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 9, 0, 0).unwrap()
}

fn launcher_input(name: &str, command: &str) -> LauncherInput {
    LauncherInput {
        project_id: None,
        needs_repo: false,
        name: name.into(),
        command: command.into(),
        working_dir: None,
        timeout_secs: None,
        enabled: true,
    }
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    let l = svc
        .create_launcher(&Actor::Human, launcher_input("L", "run {id}"))
        .unwrap();
    assert!(l.is_default);
    Env {
        svc,
        store,
        clock,
        l: l.id,
    }
}

fn other_launcher(env: &Env) -> i64 {
    env.svc
        .create_launcher(&Actor::Human, launcher_input("M", "other {id}"))
        .unwrap()
        .id
}

fn agent() -> Actor {
    Actor::Agent("bot".into())
}

fn task(env: &Env, policy: AgentPolicy) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "t".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(policy),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

fn handoff_def(launcher: i64) -> CheckDef {
    CheckDef {
        command: Some("true".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![],
        combinator: Combinator::All,
        notify_mode: NotifyMode::OnMatchHandoff,
        timeout_secs: 60,
        handoff_launcher_id: Some(launcher),
    }
}

fn plain_def() -> CheckDef {
    CheckDef {
        notify_mode: NotifyMode::Always,
        handoff_launcher_id: None,
        ..handoff_def(0)
    }
}

fn detail(env: &Env, id: i64) -> TaskDetail {
    env.svc.get_task(&Actor::Human, id).unwrap()
}

fn last_activity(env: &Env, id: i64) -> ActivityEntry {
    detail(env, id).activity.pop().unwrap()
}

fn runs(env: &Env, id: i64) -> usize {
    env.store
        .tx(|tx| ldb::list_launch_runs(tx, id, 100))
        .unwrap()
        .len()
}

fn later() -> DateTime<Utc> {
    t0() + Duration::hours(1)
}

fn is_invalid<T: std::fmt::Debug>(r: Result<T>, needle: &str) {
    match r {
        Err(Error::Invalid(m)) => assert!(m.contains(needle), "message {m:?} lacks {needle:?}"),
        other => panic!("expected Invalid({needle}), got {other:?}"),
    }
}

#[test]
fn manual_handoff_flips_policy_and_records_run() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    assert_eq!(tk.task.agent_policy, AgentPolicy::AgentOk);
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
    assert_eq!(tk.task.handoff.handed_off_at, Some(t0()));
    assert_eq!(tk.task.handoff.at, None);
    assert_eq!(tk.command, format!("run {id}"));
    assert_eq!(tk.launcher.id, env.l);
    assert_eq!(tk.trigger, LaunchTrigger::Manual);
    // The stored task matches the ticket.
    assert_eq!(detail(&env, id).task, tk.task);
    let rs = env
        .store
        .tx(|tx| ldb::list_launch_runs(tx, id, 10))
        .unwrap();
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].id, tk.run_id);
    assert_eq!(rs[0].ended_at, None);
    assert_eq!(rs[0].command, format!("run {id}"));
    assert_eq!(rs[0].launcher_name, "L");
    assert_eq!(rs[0].trigger, LaunchTrigger::Manual);
    let a = last_activity(&env, id);
    assert_eq!(a.action, "handoff_fired");
    assert_eq!(a.actor, Actor::Human);
}

#[test]
fn agents_cannot_hand_off_or_schedule() {
    let env = setup();
    let id = task(&env, AgentPolicy::AgentOk);
    env.svc.claim_task(&agent(), id).unwrap();
    for trig in [
        LaunchTrigger::Manual,
        LaunchTrigger::Time,
        LaunchTrigger::CheckMatch,
    ] {
        assert!(matches!(
            env.svc.hand_off(&agent(), id, None, trig),
            Err(Error::Forbidden(_))
        ));
    }
    match env.svc.set_handoff(&agent(), id, later(), None) {
        Err(Error::Forbidden(m)) => assert_eq!(m, "agents cannot schedule hand-offs"),
        other => panic!("expected Forbidden, got {other:?}"),
    }
    assert!(matches!(
        env.svc.set_handoff(&Actor::System, id, later(), None),
        Err(Error::Forbidden(_))
    ));
    assert_eq!(runs(&env, id), 0);
    assert_eq!(detail(&env, id).task.handoff, HandoffInfo::default());
}

#[test]
fn system_can_fire_time_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    assert!(env.svc.due_handoffs().unwrap().is_empty());
    env.clock.set(later());
    assert_eq!(env.svc.due_handoffs().unwrap(), vec![id]);
    let tk = env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::Time)
        .unwrap();
    assert_eq!(tk.launcher.id, env.l);
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
    assert_eq!(tk.task.handoff.at, None);
    assert_eq!(last_activity(&env, id).actor, Actor::System);
    assert!(env.svc.due_handoffs().unwrap().is_empty());
}

#[test]
fn set_handoff_resolves_default_at_arm_time() {
    let env = setup();
    let m = other_launcher(&env);
    let id = task(&env, AgentPolicy::HumanOnly);
    let t = env
        .svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    assert_eq!(t.handoff.state, HandoffState::Scheduled);
    assert_eq!(t.handoff.at, Some(later()));
    assert_eq!(t.handoff.launcher_id, Some(env.l));
    let a = last_activity(&env, id);
    assert_eq!(a.action, "handoff_armed");
    assert_eq!(a.actor, Actor::Human);
    env.svc.set_default_launcher(&Actor::Human, m).unwrap();
    assert_eq!(detail(&env, id).task.handoff.launcher_id, Some(env.l));
    env.clock.set(later());
    let tk = env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::Time)
        .unwrap();
    assert_eq!(tk.launcher.id, env.l);
}

#[test]
fn set_handoff_needs_an_enabled_launcher_and_a_live_task() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let disabled = env
        .svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                enabled: false,
                ..launcher_input("D", "d {id}")
            },
        )
        .unwrap();
    assert!(matches!(
        env.svc
            .set_handoff(&Actor::Human, id, later(), Some(disabled.id)),
        Err(Error::Invalid(_))
    ));
    assert!(env
        .svc
        .set_handoff(&Actor::Human, id, later(), Some(9999))
        .is_err());
    env.svc.complete_task(&Actor::Human, id).unwrap();
    assert!(matches!(
        env.svc.set_handoff(&Actor::Human, id, later(), None),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn set_handoff_without_default_is_invalid() {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store, clock);
    let id = svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "t".into(),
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
            },
        )
        .unwrap()
        .id;
    assert!(matches!(
        svc.set_handoff(&Actor::Human, id, later(), None),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        svc.hand_off(&Actor::Human, id, None, LaunchTrigger::Manual),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn one_armed_handoff_per_task() {
    let env = setup();
    // Time first, then a hand-off check is refused (human or agent).
    let a = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, a, later(), None)
        .unwrap();
    assert!(matches!(
        env.svc
            .set_check(&Actor::Human, a, CheckRole::Ready, handoff_def(env.l)),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        env.svc
            .set_check(&agent(), a, CheckRole::Ready, handoff_def(env.l)),
        Err(Error::Invalid(_))
    ));
    // A plain check is fine next to a time hand-off.
    env.svc
        .set_check(&Actor::Human, a, CheckRole::Done, plain_def())
        .unwrap();

    // Check first (even pending), then a time hand-off is refused.
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&agent(), b, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert!(matches!(
        env.svc.set_handoff(&Actor::Human, b, later(), None),
        Err(Error::Invalid(_))
    ));
    // Once the check's hand-off is cancelled, a time hand-off can be armed.
    env.svc.cancel_handoff(&Actor::Human, b).unwrap();
    env.svc
        .set_handoff(&Actor::Human, b, later(), None)
        .unwrap();
}

#[test]
fn second_fire_is_refused() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    is_invalid(
        env.svc
            .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual),
        &format!("a launch is already running for #{id}"),
    );
    assert_eq!(runs(&env, id), 1);
}

#[test]
fn check_fire_disarms_check_and_time() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    let tk = env
        .svc
        .hand_off(&Actor::System, id, Some(env.l), LaunchTrigger::CheckMatch)
        .unwrap();
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
    assert_eq!(tk.task.handoff.launcher_id, Some(env.l));
    let ch = env
        .store
        .tx(|tx| cdb::get_check(tx, c.id))
        .unwrap()
        .unwrap();
    assert_eq!(ch.stopped_reason, Some(StopReason::HandedOff));
    assert!(!ch.is_runnable_at(&tk.task, t0()));
    assert!(env.svc.due_handoffs().unwrap().is_empty());
    assert_eq!(last_activity(&env, id).actor, Actor::System);
    assert!(env
        .svc
        .launcher_users(&Actor::Human, env.l)
        .unwrap()
        .is_empty());
}

#[test]
fn check_match_without_explicit_launcher_uses_the_checks() {
    let env = setup();
    let m = other_launcher(&env);
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(m))
        .unwrap();
    let tk = env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::CheckMatch)
        .unwrap();
    assert_eq!(tk.launcher.id, m);
}

#[test]
fn manual_fire_disarms_armed_check() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    let ch = env
        .store
        .tx(|tx| cdb::get_check(tx, c.id))
        .unwrap()
        .unwrap();
    assert_eq!(ch.stopped_reason, Some(StopReason::HandedOff));
}

#[test]
fn time_fire_clears_the_schedule() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    // A manual fire before the time disarms the time trigger too.
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    env.clock.set(later());
    assert!(env.svc.due_handoffs().unwrap().is_empty());
    let t = detail(&env, id).task;
    assert_eq!(t.handoff.at, None);
    assert_eq!(t.handoff.state, HandoffState::Fired);
}

#[test]
fn agent_can_cancel_check_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.svc.cancel_handoff(&agent(), id).unwrap();
    let ch = env
        .store
        .tx(|tx| cdb::get_check(tx, c.id))
        .unwrap()
        .unwrap();
    assert_eq!(ch.stopped_reason, Some(StopReason::Cancelled));
    let a = last_activity(&env, id);
    assert_eq!(a.action, "handoff_cancelled");
    assert_eq!(a.actor, agent());
}

#[test]
fn agent_can_cancel_time_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    let t = env.svc.cancel_handoff(&agent(), id).unwrap();
    assert_eq!(t.handoff.state, HandoffState::None);
    assert_eq!(t.handoff.at, None);
    assert_eq!(t.handoff.launcher_id, None);
    assert_eq!(detail(&env, id).task, t);
    assert_eq!(last_activity(&env, id).action, "handoff_cancelled");
    env.clock.set(later());
    assert!(env.svc.due_handoffs().unwrap().is_empty());
}

#[test]
fn cancel_without_armed_is_invalid() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    is_invalid(
        env.svc.cancel_handoff(&Actor::Human, id),
        "no armed hand-off",
    );
    // A plain check is not a hand-off.
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Done, plain_def())
        .unwrap();
    is_invalid(env.svc.cancel_handoff(&agent(), id), "no armed hand-off");
    // A fired hand-off is no longer armed.
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    is_invalid(
        env.svc.cancel_handoff(&Actor::Human, id),
        "no armed hand-off",
    );
}

#[test]
fn completing_task_cancels_time_handoff() {
    let env = setup();
    let a = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, a, later(), None)
        .unwrap();
    let t = env.svc.complete_task(&Actor::Human, a).unwrap();
    assert_eq!(t.status, Status::Done);
    assert_eq!(t.handoff.state, HandoffState::None);
    let stored = detail(&env, a);
    assert_eq!(stored.task, t);
    assert_eq!(stored.task.handoff.state, HandoffState::None);
    assert_eq!(stored.task.handoff.at, None);
    let last = stored.activity.last().unwrap();
    assert_eq!(last.action, "handoff_cancelled");
    assert_eq!(last.actor, Actor::Human);

    // Cancelling via update_task does the same.
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, b, later(), None)
        .unwrap();
    let t = env
        .svc
        .update_task(
            &Actor::Human,
            b,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.handoff.state, HandoffState::None);
    assert_eq!(detail(&env, b).task, t);
    assert_eq!(
        detail(&env, b).activity.last().unwrap().action,
        "handoff_cancelled"
    );
    env.clock.set(later());
    assert!(env.svc.due_handoffs().unwrap().is_empty());
}

#[test]
fn agent_reproposal_sends_handoff_check_to_pending() {
    let env = setup();
    let m = other_launcher(&env);
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert_eq!(c.approval, ApprovalState::Approved);
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(m))
        .unwrap();
    assert_eq!(p.approval, ApprovalState::Pending);
    let t = detail(&env, id).task;
    assert!(!p.is_runnable_at(&t, t0()));
    let h = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(m))
        .unwrap();
    assert_eq!(h.approval, ApprovalState::Approved);
    assert_eq!(h.stopped_reason, None);
    assert!(h.is_runnable_at(&t, t0()));
}

#[test]
fn agent_set_check_keeps_stop_reason_human_clears_it() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.svc.cancel_handoff(&Actor::Human, id).unwrap();
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert_eq!(p.stopped_reason, Some(StopReason::Cancelled));
    let h = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert_eq!(h.stopped_reason, None);
}

#[test]
fn set_check_rejects_unknown_or_disabled_launcher() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let disabled = env
        .svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                enabled: false,
                ..launcher_input("D", "d {id}")
            },
        )
        .unwrap();
    for actor in [Actor::Human, agent()] {
        assert!(matches!(
            env.svc
                .set_check(&actor, id, CheckRole::Ready, handoff_def(9999)),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            env.svc
                .set_check(&actor, id, CheckRole::Ready, handoff_def(disabled.id)),
            Err(Error::Invalid(_))
        ));
    }
    assert!(detail(&env, id).checks.ready.is_none());
}

#[test]
fn human_create_with_inline_check_on_disabled_launcher_creates_nothing() {
    let env = setup();
    let disabled = env
        .svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                enabled: false,
                ..launcher_input("D", "d {id}")
            },
        )
        .unwrap();
    let r = env.svc.create_task_with_check(
        &Actor::Human,
        NewTask {
            title: "t".into(),
            notes: String::new(),
            due_at: None,
            remind_at: None,
            project: None,
            tags: vec![],
            source: None,
            agent_policy: Some(AgentPolicy::AgentOk),
            review_required: None,
            ticket: None,
            branch: None,
            out_of_scope: String::new(),
        },
        Some((CheckRole::Ready, handoff_def(disabled.id))),
    );
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .is_empty());
}

#[test]
fn inline_handoff_check_follows_set_check_approval_rules() {
    let env = setup();
    let new = || NewTask {
        title: "t".into(),
        notes: String::new(),
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        source: None,
        agent_policy: Some(AgentPolicy::AgentOk),
        review_required: None,
        ticket: None,
        branch: None,
        out_of_scope: String::new(),
    };
    let (_, c) = env
        .svc
        .create_task_with_check(
            &Actor::Human,
            new(),
            Some((CheckRole::Ready, handoff_def(env.l))),
        )
        .unwrap();
    let c = c.unwrap();
    assert_eq!(c.approval, ApprovalState::Approved);
    assert_eq!(c.approved_hash, Some(def_hash(&c.def)));
    assert_eq!(c.stopped_reason, None);
    assert!(!c.run_requested);

    let (_, c) = env
        .svc
        .create_task_with_check(
            &agent(),
            new(),
            Some((CheckRole::Ready, handoff_def(env.l))),
        )
        .unwrap();
    let c = c.unwrap();
    assert_eq!(c.approval, ApprovalState::Pending);
    assert_eq!(c.approved_hash, None);
    assert_eq!(c.def.handoff_launcher_id, Some(env.l));
    assert_eq!(c.stopped_reason, None);
    assert!(!c.run_requested);
}

#[test]
fn disabled_launcher_at_fire_time_is_refused_not_substituted() {
    let env = setup();
    let other = other_launcher(&env);
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    // Bypass the service's in-use guard.
    env.store
        .tx(|tx| {
            let mut l = ldb::get_launcher(tx, env.l)?.unwrap();
            l.enabled = false;
            l.is_default = false;
            ldb::update_launcher(tx, &l)?;
            let mut o = ldb::get_launcher(tx, other)?.unwrap();
            o.is_default = true;
            ldb::update_launcher(tx, &o)
        })
        .unwrap();
    env.clock.set(later());
    assert!(matches!(
        env.svc
            .hand_off(&Actor::System, id, None, LaunchTrigger::Time),
        Err(Error::Invalid(_))
    ));
    assert_eq!(runs(&env, id), 0);
    let t = detail(&env, id).task;
    assert_eq!(t.handoff.state, HandoffState::Scheduled);
    assert_eq!(t.agent_policy, AgentPolicy::HumanOnly);
    // Explicitly naming a disabled launcher is refused as well.
    assert!(matches!(
        env.svc
            .hand_off(&Actor::Human, id, Some(env.l), LaunchTrigger::Manual),
        Err(Error::Invalid(_))
    ));
    assert_eq!(runs(&env, id), 0);
}

#[test]
fn hand_off_refused_for_done_task() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc.complete_task(&Actor::Human, id).unwrap();
    assert!(matches!(
        env.svc
            .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual),
        Err(Error::Invalid(_))
    ));
    assert_eq!(runs(&env, id), 0);
    assert_eq!(detail(&env, id).task.agent_policy, AgentPolicy::HumanOnly);
}

#[test]
fn update_task_enforces_due_change_rule_for_agents() {
    let env = setup();
    let id = task(&env, AgentPolicy::AgentOk);
    let due = t0() + Duration::days(2);
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                due_at: Some(Some(due)),
                ..Default::default()
            },
        )
        .unwrap();
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Done, plain_def())
        .unwrap();
    env.svc.claim_task(&agent(), id).unwrap();
    let set_due = |d: Option<DateTime<Utc>>| {
        env.svc.update_task(
            &agent(),
            id,
            TaskPatch {
                due_at: Some(d),
                ..Default::default()
            },
        )
    };
    assert!(matches!(
        set_due(Some(due + Duration::hours(1))),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(set_due(None), Err(Error::Forbidden(_))));
    assert_eq!(detail(&env, id).task.due_at, Some(due));
    let t = set_due(Some(due - Duration::hours(1))).unwrap();
    assert_eq!(t.due_at, Some(due - Duration::hours(1)));
}

#[test]
fn time_trigger_requires_a_due_scheduled_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    // Nothing armed.
    assert!(matches!(
        env.svc
            .hand_off(&Actor::System, id, None, LaunchTrigger::Time),
        Err(Error::Invalid(_))
    ));
    // Armed but not yet due.
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    assert!(matches!(
        env.svc
            .hand_off(&Actor::System, id, None, LaunchTrigger::Time),
        Err(Error::Invalid(_))
    ));
    // Cancelled after being selected as due.
    env.clock.set(later());
    assert_eq!(env.svc.due_handoffs().unwrap(), vec![id]);
    env.svc.cancel_handoff(&agent(), id).unwrap();
    assert!(matches!(
        env.svc
            .hand_off(&Actor::System, id, None, LaunchTrigger::Time),
        Err(Error::Invalid(_))
    ));
    assert_eq!(runs(&env, id), 0);
    assert_eq!(detail(&env, id).task.agent_policy, AgentPolicy::HumanOnly);
}

#[test]
fn check_trigger_requires_an_approved_running_handoff_check() {
    let env = setup();
    let m = other_launcher(&env);
    let fire = |id: i64, l: Option<i64>| {
        env.svc
            .hand_off(&Actor::System, id, l, LaunchTrigger::CheckMatch)
    };
    // Pending agent proposal: never fires.
    let a = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&agent(), a, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert!(matches!(fire(a, None), Err(Error::Invalid(_))));
    // A plain check doesn't hand off.
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&Actor::Human, b, CheckRole::Done, plain_def())
        .unwrap();
    assert!(matches!(fire(b, Some(env.l)), Err(Error::Invalid(_))));
    // Approved, but asked for a different launcher than approved.
    let c = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&Actor::Human, c, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert!(matches!(fire(c, Some(m)), Err(Error::Invalid(_))));
    // Cancelled check.
    env.svc.cancel_handoff(&agent(), c).unwrap();
    assert!(matches!(fire(c, None), Err(Error::Invalid(_))));
    // Past the task's due time.
    let d = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .update_task(
            &Actor::Human,
            d,
            TaskPatch {
                due_at: Some(Some(later())),
                ..Default::default()
            },
        )
        .unwrap();
    env.svc
        .set_check(&Actor::Human, d, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.clock.set(later());
    assert!(matches!(fire(d, None), Err(Error::Invalid(_))));
    for id in [a, b, c, d] {
        assert_eq!(runs(&env, id), 0);
        assert_eq!(detail(&env, id).task.agent_policy, AgentPolicy::HumanOnly);
    }
}

#[test]
fn approving_rejected_handoff_check_respects_time_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.svc.reject_check(&Actor::Human, c.id).unwrap();
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    assert!(matches!(
        env.svc
            .approve_check(&Actor::Human, c.id, &c.current_hash()),
        Err(Error::Invalid(_))
    ));
    let ch = env
        .store
        .tx(|tx| cdb::get_check(tx, c.id))
        .unwrap()
        .unwrap();
    assert_eq!(ch.approval, ApprovalState::Rejected);
}

#[test]
fn approving_rejected_handoff_check_with_disabled_launcher_is_invalid() {
    let env = setup();
    let m = other_launcher(&env);
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(m))
        .unwrap();
    env.svc.reject_check(&Actor::Human, c.id).unwrap();
    // A rejected check doesn't hold its launcher in use.
    env.svc
        .update_launcher(
            &Actor::Human,
            m,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                enabled: false,
                ..launcher_input("M", "other {id}")
            },
        )
        .unwrap();
    assert!(matches!(
        env.svc
            .approve_check(&Actor::Human, c.id, &c.current_hash()),
        Err(Error::Invalid(_))
    ));
}

fn run_out(code: Option<i32>, stderr: &str, timed_out: bool) -> RunOutput {
    RunOutput {
        exit_code: code,
        stdout: String::new(),
        stderr: stderr.into(),
        timed_out,
        truncated: false,
    }
}

fn get_check(env: &Env, id: i64) -> Check {
    env.store
        .tx(|tx| Ok(cdb::get_check(tx, id)?.unwrap()))
        .unwrap()
}

#[test]
fn approving_after_cancel_clears_stop_and_runs() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    env.svc.cancel_handoff(&agent(), id).unwrap();
    // The agent re-proposes a plain check; the stop stays while pending.
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, plain_def())
        .unwrap();
    assert_eq!(p.stopped_reason, Some(StopReason::Cancelled));
    let c = env
        .svc
        .approve_check(&Actor::Human, p.id, &p.current_hash())
        .unwrap();
    assert_eq!(c.approval, ApprovalState::Approved);
    assert_eq!(c.stopped_reason, None);
    assert_eq!(get_check(&env, p.id).stopped_reason, None);
    env.clock.advance(Duration::seconds(301));
    assert!(env.svc.due_checks().unwrap().contains(&p.id));
}

#[test]
fn approving_after_fired_handoff_rearms() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    let tk = env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::CheckMatch)
        .unwrap();
    assert_eq!(
        get_check(&env, c.id).stopped_reason,
        Some(StopReason::HandedOff)
    );
    env.svc
        .finish_launch(tk.run_id, run_out(Some(0), "", false), false)
        .unwrap();
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert_eq!(p.stopped_reason, Some(StopReason::HandedOff));
    let a = env
        .svc
        .approve_check(&Actor::Human, p.id, &p.current_hash())
        .unwrap();
    assert_eq!(a.stopped_reason, None);
    assert_eq!(
        env.svc.launcher_users(&Actor::Human, env.l).unwrap(),
        vec![id]
    );
    env.clock.advance(Duration::seconds(301));
    assert!(env.svc.due_checks().unwrap().contains(&p.id));
}

#[test]
fn arming_is_refused_while_a_launch_runs() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    // An agent proposal (pending) made before the launch.
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    is_invalid(
        env.svc.set_handoff(&Actor::Human, id, later(), None),
        "launch is still running",
    );
    is_invalid(
        env.svc
            .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l)),
        "launch is still running",
    );
    is_invalid(
        env.svc
            .approve_check(&Actor::Human, p.id, &p.current_hash()),
        "launch is still running",
    );
    // A plain check is not a hand-off: allowed.
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Done, plain_def())
        .unwrap();
    env.svc
        .finish_launch(tk.run_id, run_out(Some(0), "", false), false)
        .unwrap();
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
}

#[test]
fn set_handoff_refuses_past_or_now() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    for at in [t0(), t0() - Duration::minutes(5)] {
        is_invalid(
            env.svc.set_handoff(&Actor::Human, id, at, None),
            "hand-off time must be in the future",
        );
    }
    assert_eq!(detail(&env, id).task.handoff.state, HandoffState::None);
}

#[test]
fn mark_failed_is_noop_while_a_launch_runs() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    // A launch already running (armed before it, bypassing the guard).
    env.store
        .tx(|tx| {
            ldb::insert_launch_run(
                tx,
                &dotic_core::launchers::LaunchRun {
                    id: 0,
                    task_id: id,
                    launcher_id: Some(env.l),
                    launcher_name: "L".into(),
                    command: format!("run {id}"),
                    trigger: LaunchTrigger::Manual,
                    started_at: t0(),
                    ended_at: None,
                    output: None,
                    interrupted: false,
                    session_id: None,
                    workspace_id: None,
                },
            )
        })
        .unwrap();
    env.clock.set(later());
    assert!(env
        .svc
        .mark_handoff_failed(id, LaunchTrigger::Time, "a launch is already running")
        .unwrap()
        .is_none());
    let t = detail(&env, id).task;
    assert_eq!(t.handoff.state, HandoffState::Scheduled);
    assert_eq!(t.handoff.at, Some(later()));
}

#[test]
fn launch_again_reuses_stored_launcher_without_fallback() {
    let env = setup();
    let m = other_launcher(&env);
    for gone in ["disabled", "deleted"] {
        let id = task(&env, AgentPolicy::HumanOnly);
        let tk = env
            .svc
            .hand_off(&Actor::Human, id, Some(m), LaunchTrigger::Manual)
            .unwrap();
        env.svc
            .finish_launch(tk.run_id, run_out(Some(1), "boom", false), false)
            .unwrap();
        assert_eq!(detail(&env, id).task.handoff.state, HandoffState::Failed);
        // Launch again: no launcher given, the stored one (not the default) runs.
        let again = env
            .svc
            .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
            .unwrap();
        assert_eq!(again.launcher.id, m);
        assert_eq!(again.command, format!("other {id}"));
        env.svc
            .finish_launch(again.run_id, run_out(Some(1), "boom", false), false)
            .unwrap();
        if gone == "disabled" {
            env.svc
                .update_launcher(
                    &Actor::Human,
                    m,
                    LauncherInput {
                        project_id: None,
                        needs_repo: false,
                        enabled: false,
                        ..launcher_input("M", "other {id}")
                    },
                )
                .unwrap();
            is_invalid(
                env.svc
                    .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual),
                "disabled",
            );
            // Re-enable for the next round.
            env.svc
                .update_launcher(&Actor::Human, m, launcher_input("M", "other {id}"))
                .unwrap();
        } else {
            env.svc.delete_launcher(&Actor::Human, m).unwrap();
            is_invalid(
                env.svc
                    .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual),
                "does not exist",
            );
        }
        assert_eq!(runs(&env, id), 2, "no fallback launch");
        assert_eq!(detail(&env, id).task.handoff.state, HandoffState::Failed);
    }
}

#[test]
fn project_default_preferred_for_manual_handoff() {
    let env = setup();
    let h = Actor::Human;
    let p = env
        .svc
        .create_project(
            &h,
            ProjectInput {
                name: "P".into(),
                repo_path: None,
                base_branch: None,
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap();
    let pl = env
        .svc
        .create_launcher(
            &h,
            LauncherInput {
                project_id: Some(p.id),
                ..launcher_input("PL", "prun {id}")
            },
        )
        .unwrap();
    env.svc
        .update_project(
            &h,
            p.id,
            ProjectInput {
                name: "P".into(),
                repo_path: None,
                base_branch: None,
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: Some(pl.id),
                review_agent_work: None,
            },
        )
        .unwrap();
    let mk = |project: Option<&str>| {
        env.svc
            .create_task(
                &h,
                NewTask {
                    title: "t".into(),
                    notes: String::new(),
                    due_at: None,
                    remind_at: None,
                    project: project.map(Into::into),
                    tags: vec![],
                    source: None,
                    agent_policy: None,
                    review_required: None,
                    ticket: None,
                    branch: None,
                    out_of_scope: String::new(),
                },
            )
            .unwrap()
            .id
    };
    let at = t0() + Duration::hours(1);
    let in_p = mk(Some("P"));
    let t = env.svc.set_handoff(&h, in_p, at, None).unwrap();
    assert_eq!(t.handoff.launcher_id, Some(pl.id));
    // A task outside the project gets the app default and can't use PL.
    let out = mk(None);
    let t = env.svc.set_handoff(&h, out, at, None).unwrap();
    assert_eq!(t.handoff.launcher_id, Some(env.l));
    let e = env.svc.set_handoff(&h, out, at, Some(pl.id)).unwrap_err();
    assert!(e.to_string().contains("can't be used for"), "{e}");
}

// ---- pinning and fire() planning ----

fn extra_dir() -> String {
    let d = std::env::temp_dir().join("dotic extra dir");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn project_in(env: &Env, name: &str, repo: Option<&str>) -> i64 {
    env.svc
        .create_project(
            &Actor::Human,
            ProjectInput {
                name: name.into(),
                repo_path: repo.map(Into::into),
                base_branch: Some("main".into()),
                extra_dirs: vec![extra_dir()],
                setup_command: Some("make setup".into()),
                setup_timeout_secs: Some(42),
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap()
        .id
}

fn project_task(env: &Env, project: Option<&str>, policy: AgentPolicy) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "t".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: project.map(Into::into),
                tags: vec![],
                source: None,
                agent_policy: Some(policy),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

fn new_launcher(env: &Env, name: &str, command: &str, needs_repo: bool) -> i64 {
    env.svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                needs_repo,
                ..launcher_input(name, command)
            },
        )
        .unwrap()
        .id
}

fn set_project(env: &Env, id: i64, project: &str) {
    env.svc.claim_task(&agent(), id).unwrap();
    env.svc
        .update_task(
            &agent(),
            id,
            TaskPatch {
                project: Some(Some(project.into())),
                ..Default::default()
            },
        )
        .unwrap();
}

const PIN_COPY: &str = "project changed since the hand-off was armed — re-arm it";

#[test]
fn agent_project_change_after_arming_refuses_launch() {
    let env = setup();
    project_in(&env, "London", None);
    let id = project_task(&env, Some("London"), AgentPolicy::AgentOk);
    let t = env
        .svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    assert_eq!(t.handoff.project.as_deref(), Some("London"));
    set_project(&env, id, "auto-dotic");
    env.clock.set(later());
    is_invalid(
        env.svc
            .hand_off(&Actor::System, id, None, LaunchTrigger::Time),
        PIN_COPY,
    );
    assert_eq!(runs(&env, id), 0);
    // A manual hand-off is a human's own choice and is not pinned.
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
}

#[test]
fn check_armed_pins_project() {
    let env = setup();
    project_in(&env, "London", None);
    let id = project_task(&env, Some("London"), AgentPolicy::AgentOk);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    assert_eq!(
        detail(&env, id).task.handoff.project.as_deref(),
        Some("London")
    );
    set_project(&env, id, "auto-dotic");
    match env.svc.hand_off_on_match(c.id, &c.current_hash()).unwrap() {
        CheckHandoff::Failed(_, reason) => assert_eq!(reason, PIN_COPY),
        other => panic!("{other:?}"),
    }
    assert_eq!(runs(&env, id), 0);
}

#[test]
fn cancel_clears_the_pin() {
    let env = setup();
    project_in(&env, "London", None);
    let id = project_task(&env, Some("London"), AgentPolicy::AgentOk);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    env.svc.cancel_handoff(&Actor::Human, id).unwrap();
    assert_eq!(detail(&env, id).task.handoff, HandoffInfo::default());
}

#[test]
fn needs_repo_refused_without_repo() {
    let env = setup();
    project_in(&env, "NoRepo", None);
    let nl = new_launcher(&env, "NeedsRepo", "go {id}", true);
    let id = project_task(&env, Some("NoRepo"), AgentPolicy::AgentOk);
    is_invalid(
        env.svc
            .hand_off(&Actor::Human, id, Some(nl), LaunchTrigger::Manual),
        &format!("#{id} has no project repo; launcher 'NeedsRepo' needs one"),
    );
    assert_eq!(runs(&env, id), 0);
    // No project at all: also refused.
    let g = project_task(&env, None, AgentPolicy::AgentOk);
    is_invalid(
        env.svc
            .hand_off(&Actor::Human, g, Some(nl), LaunchTrigger::Manual),
        "needs one",
    );
}

fn run_row(env: &Env, run_id: i64) -> dotic_core::launchers::LaunchRun {
    env.store
        .tx(|tx| Ok(ldb::get_launch_run(tx, run_id)?.unwrap()))
        .unwrap()
}

#[test]
fn ticket_has_session_and_plan() {
    let repo = std::env::temp_dir().to_string_lossy().into_owned();
    let env = setup();
    let pid = project_in(&env, "London", Some(&repo));
    let l = new_launcher(&env, "S", "go {id} {session_id} {add_dirs}", false);
    let id = project_task(&env, Some("London"), AgentPolicy::AgentOk);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, Some(l), LaunchTrigger::Manual)
        .unwrap();
    let sid = tk.session_id.clone().unwrap();
    assert_eq!(sid.len(), 36);
    let parts: Vec<_> = sid.split('-').map(str::len).collect();
    assert_eq!(parts, vec![8, 4, 4, 4, 12]);
    assert_eq!(&sid[14..15], "4");
    assert!(sid
        .chars()
        .all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    let plan = tk.workspace.clone().unwrap();
    assert_eq!(plan.project_id, pid);
    assert_eq!(
        plan.repo_path,
        std::fs::canonicalize(&repo).unwrap().to_string_lossy()
    );
    assert_eq!(plan.base_branch.as_deref(), Some("main"));
    assert_eq!(plan.setup_command.as_deref(), Some("make setup"));
    assert_eq!(plan.setup_timeout_secs, 42);
    assert_eq!(
        tk.command,
        format!("go {id} {sid} --add-dir '{}'", extra_dir())
    );
    let row = run_row(&env, tk.run_id);
    assert_eq!(row.session_id.as_deref(), Some(sid.as_str()));
    assert_eq!(row.command, tk.command);
    assert!(tk.mcp.is_none());
}

#[test]
fn no_session_placeholder_no_session() {
    let env = setup();
    let id = project_task(&env, None, AgentPolicy::AgentOk);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    assert_eq!(tk.session_id, None);
    assert_eq!(run_row(&env, tk.run_id).session_id, None);
}

#[test]
fn general_launcher_without_repo_runs_as_before() {
    let env = setup();
    let id = project_task(&env, None, AgentPolicy::AgentOk);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    assert!(tk.workspace.is_none());
    assert!(tk.mcp.is_none());
    assert_eq!(tk.command, format!("run {id}"));
    assert_eq!(tk.launcher.working_dir, None);
}

#[test]
fn mcp_placeholder_mints_named_token() {
    let dir = std::env::temp_dir().join("dotic-mcp-test");
    let env = {
        let mut e = setup();
        e.svc = e.svc.clone().with_launch_mcp_dir(dir.clone());
        e
    };
    let m = new_launcher(&env, "Mcp", "go {id} {mcp_config}", false);
    let id = project_task(&env, None, AgentPolicy::AgentOk);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, Some(m), LaunchTrigger::Manual)
        .unwrap();
    let mcp = tk.mcp.clone().unwrap();
    let name = format!("launch #{} (Mcp)", tk.run_id);
    assert_eq!(mcp.path, dir.join(format!("run-{}.json", tk.run_id)));
    assert_eq!(
        tokens::verify_token(&env.store, &mcp.token, t0()).unwrap(),
        Some(name.clone())
    );
    assert!(tk
        .command
        .contains(&format!("--mcp-config '{}'", mcp.path.display())));
    assert!(!tk.command.contains(&mcp.token));
    // The app's own token is not one the user manages.
    assert!(tokens::list_tokens(&env.store).unwrap().is_empty());
    // Without the placeholder no token is minted.
    let id2 = project_task(&env, None, AgentPolicy::AgentOk);
    env.svc
        .finish_launch(
            tk.run_id,
            RunOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            },
            false,
        )
        .unwrap();
    let tk2 = env
        .svc
        .hand_off(&Actor::Human, id2, None, LaunchTrigger::Manual)
        .unwrap();
    assert!(tk2.mcp.is_none());
    // Finishing the first launch deleted its token; the second minted none.
    assert_eq!(
        tokens::verify_token(&env.store, &mcp.token, t0()).unwrap(),
        None
    );
    assert!(env
        .store
        .dump_table_text("agent_tokens")
        .unwrap()
        .is_empty());
}

#[test]
fn mcp_placeholder_without_dir_is_refused() {
    let env = setup();
    let m = new_launcher(&env, "Mcp", "go {id} {mcp_config}", false);
    let id = project_task(&env, None, AgentPolicy::AgentOk);
    is_invalid(
        env.svc
            .hand_off(&Actor::Human, id, Some(m), LaunchTrigger::Manual),
        "launch MCP folder is not configured",
    );
    assert_eq!(runs(&env, id), 0);
    assert!(tokens::list_tokens(&env.store).unwrap().is_empty());
}

fn set_status(env: &Env, id: i64, status: Status) {
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(status),
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn time_handoff_held_while_awaiting_review() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .set_handoff(&Actor::Human, id, later(), None)
        .unwrap();
    set_status(&env, id, Status::AwaitingReview);
    env.clock.set(later());
    assert!(env.svc.due_handoffs().unwrap().is_empty());
    assert!(env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::Time)
        .is_err());
    // Held, not failed: the race path doesn't mark it failed either.
    assert_eq!(
        env.svc
            .mark_handoff_failed(id, LaunchTrigger::Time, "x")
            .unwrap(),
        None
    );
    let t = detail(&env, id).task;
    assert_eq!(t.handoff.state, HandoffState::Scheduled);
    assert_eq!(runs(&env, id), 0);
    // Back to Open: it fires normally.
    set_status(&env, id, Status::Open);
    assert_eq!(env.svc.due_handoffs().unwrap(), vec![id]);
    let tk = env
        .svc
        .hand_off(&Actor::System, id, None, LaunchTrigger::Time)
        .unwrap();
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
}

#[test]
fn ready_check_does_not_hand_off_in_review() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    set_status(&env, id, Status::AwaitingReview);
    let out = env.svc.hand_off_on_match(c.id, &c.current_hash()).unwrap();
    assert!(matches!(out, CheckHandoff::Skipped), "{out:?}");
    assert!(env
        .svc
        .hand_off(&Actor::System, id, Some(env.l), LaunchTrigger::CheckMatch)
        .is_err());
    assert_eq!(runs(&env, id), 0);
    // Still armed, not stopped.
    assert_eq!(get_check(&env, c.id).stopped_reason, None);
    // A command-less when-ready check waits too.
    let b = task(&env, AgentPolicy::HumanOnly);
    let w = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&Actor::Human, w, vec![dotic_core::prs::BlockerRef::Task(b)])
        .unwrap();
    env.svc
        .set_check(
            &Actor::Human,
            w,
            CheckRole::Ready,
            CheckDef {
                command: None,
                schedule: None,
                ..handoff_def(env.l)
            },
        )
        .unwrap();
    set_status(&env, w, Status::AwaitingReview);
    env.svc.complete_task(&Actor::Human, b).unwrap();
    assert!(env.svc.fire_ready_on_unblock().unwrap().is_empty());
    assert_eq!(runs(&env, w), 0);
    // The human's Hand off now still overrides.
    env.svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    // Back to Open: the when-ready check fires.
    set_status(&env, w, Status::Open);
    let fired = env.svc.fire_ready_on_unblock().unwrap();
    assert!(
        matches!(fired.as_slice(), [CheckHandoff::Fired(_)]),
        "{fired:?}"
    );
}

#[test]
fn blocker_added_during_ready_run_holds_handoff() {
    let env = setup();
    let id = task(&env, AgentPolicy::HumanOnly);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    // The run started unblocked; a blocker lands before it matches.
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(
            &Actor::Human,
            id,
            vec![dotic_core::prs::BlockerRef::Task(b)],
        )
        .unwrap();
    let out = env.svc.hand_off_on_match(c.id, &c.current_hash()).unwrap();
    assert!(matches!(out, CheckHandoff::Skipped), "{out:?}");
    assert_eq!(runs(&env, id), 0);
    let ch = get_check(&env, c.id);
    assert_eq!(ch.stopped_reason, None, "still armed, not failed");
    assert_ne!(detail(&env, id).task.handoff.state, HandoffState::Failed);
    // Once unblocked, the next match fires.
    env.svc.complete_task(&Actor::Human, b).unwrap();
    let out = env.svc.hand_off_on_match(c.id, &c.current_hash()).unwrap();
    assert!(matches!(out, CheckHandoff::Fired(_)), "{out:?}");
}
