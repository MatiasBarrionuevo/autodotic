use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::prs::BlockerRef;
use dotic_core::service::*;
use dotic_core::store::tasks as tdb;
use dotic_core::*;
use serde_json::json;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap()
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    Env { svc, store, clock }
}

fn bot() -> Actor {
    Actor::Agent("bot".into())
}

fn new_task(title: &str, notes: &str, project: Option<&str>, ticket: Option<&str>) -> NewTask {
    NewTask {
        title: title.into(),
        notes: notes.into(),
        due_at: None,
        remind_at: None,
        project: project.map(String::from),
        tags: vec![],
        source: None,
        agent_policy: Some(AgentPolicy::AgentOk),
        review_required: None,
        ticket: ticket.map(String::from),
        branch: None,
        out_of_scope: String::new(),
    }
}

/// A task created by the human (never checked for duplicates).
fn human_task(env: &Env, title: &str, notes: &str, project: Option<&str>) -> i64 {
    env.svc
        .create_task(&Actor::Human, new_task(title, notes, project, None))
        .unwrap()
        .id
}

fn safari(env: &Env, project: Option<&str>) -> i64 {
    human_task(
        env,
        "Fix Safari login redirect loop",
        "LoginForm redirects back to /login after auth on Safari",
        project,
    )
}

const BOUNCE: &str = "Investigate LoginForm Safari auth bounce";

fn agent_create(env: &Env, input: NewTask, checked: &[i64]) -> CreateOutcome {
    env.svc
        .create_task_checked(&bot(), input, None, vec![], None, checked)
        .unwrap()
}

fn candidate_ids(o: &CreateOutcome) -> Vec<i64> {
    match o {
        CreateOutcome::PossibleDuplicates(c) => c.iter().map(|c| c.id).collect(),
        CreateOutcome::Created(..) => vec![],
    }
}

fn count(env: &Env, table: &str) -> i64 {
    env.store
        .tx(|tx| Ok(tx.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn same_work_different_words_matches() {
    let env = setup();
    let id = safari(&env, Some("web"));
    let out = agent_create(&env, new_task(BOUNCE, "", Some("web"), None), &[]);
    let CreateOutcome::PossibleDuplicates(c) = out else {
        panic!("expected a refusal, got {out:?}");
    };
    assert_eq!(
        c,
        vec![DuplicateCandidate {
            id,
            title: "Fix Safari login redirect loop".into(),
            status: Status::Open,
            project: Some("web".into()),
            ticket: None,
        }]
    );
}

#[test]
fn unrelated_same_project_does_not_match() {
    let env = setup();
    human_task(&env, BOUNCE, "", Some("web"));
    let out = agent_create(
        &env,
        new_task("Update CI cache key", "", Some("web"), None),
        &[],
    );
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn one_common_word_is_not_enough() {
    let env = setup();
    safari(&env, None);
    let out = agent_create(&env, new_task("Fix typo in README", "", None, None), &[]);
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn other_projects_are_out_of_scope_but_no_project_sees_all() {
    let env = setup();
    let id = safari(&env, Some("web"));
    let out = agent_create(&env, new_task(BOUNCE, "", Some("api"), None), &[]);
    let CreateOutcome::Created(api, _) = out else {
        panic!("{out:?}")
    };
    // With no project, both projects are searched.
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    let mut ids = candidate_ids(&out);
    ids.sort();
    assert_eq!(ids, vec![id, api.id]);
}

#[test]
fn same_ticket_first_any_project() {
    let env = setup();
    let text = safari(&env, Some("web"));
    // Same ticket, another project, no words in common.
    let ticketed = env
        .svc
        .create_task(
            &Actor::Human,
            new_task("Coordinate rollout", "", Some("api"), Some("PDS-7")),
        )
        .unwrap()
        .id;
    let out = agent_create(&env, new_task(BOUNCE, "", Some("web"), Some("pds-7")), &[]);
    assert_eq!(candidate_ids(&out), vec![ticketed, text]);
    let CreateOutcome::PossibleDuplicates(c) = out else {
        unreachable!()
    };
    assert_eq!(c[0].ticket.as_deref(), Some("PDS-7"));
    assert_eq!(c[0].project.as_deref(), Some("api"));
}

#[test]
fn out_of_scope_text_counts() {
    let env = setup();
    let mut input = new_task("Tidy auth module", "", None, None);
    input.out_of_scope = "Do not touch the LoginForm Safari workaround".into();
    let id = env.svc.create_task(&Actor::Human, input).unwrap().id;
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    assert_eq!(candidate_ids(&out), vec![id]);
}

#[test]
fn status_window() {
    let env = setup();
    let cancelled = safari(&env, None);
    env.svc
        .update_task(
            &Actor::Human,
            cancelled,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    let old = safari(&env, None);
    env.clock.set(t0() - Duration::days(15));
    env.svc.complete_task(&Actor::Human, old).unwrap();
    let recent = safari(&env, None);
    env.clock.set(t0() - Duration::days(3));
    env.svc.complete_task(&Actor::Human, recent).unwrap();
    let review = safari(&env, None);
    env.store
        .tx(|tx| {
            let mut t = tdb::get_task(tx, review)?.unwrap();
            t.status = Status::AwaitingReview;
            tdb::update_task(tx, &t)
        })
        .unwrap();
    env.clock.set(t0());

    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    let mut ids = candidate_ids(&out);
    ids.sort();
    assert_eq!(ids, vec![recent, review]);
}

fn check_def() -> CheckDef {
    CheckDef {
        command: Some("true".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![Condition::ExitCode {
            op: CmpOp::Eq,
            value: 0,
        }],
        combinator: Combinator::All,
        notify_mode: NotifyMode::OnMatch,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

#[test]
fn refusal_creates_nothing() {
    let env = setup();
    let id = safari(&env, None);
    let blocker = human_task(&env, "Unrelated blocker", "", None);
    let (tasks, checks, blockers, activity) = (
        count(&env, "tasks"),
        count(&env, "checks"),
        count(&env, "task_blockers"),
        count(&env, "activity"),
    );
    let out = env
        .svc
        .create_task_checked(
            &bot(),
            new_task(BOUNCE, "", None, None),
            Some((CheckRole::Done, check_def())),
            vec![BlockerRef::Task(blocker)],
            Some("https://github.com/o/r/pull/3".into()),
            &[],
        )
        .unwrap();
    assert_eq!(candidate_ids(&out), vec![id]);
    assert_eq!(count(&env, "tasks"), tasks);
    assert_eq!(count(&env, "checks"), checks);
    assert_eq!(count(&env, "task_blockers"), blockers);
    assert_eq!(count(&env, "pull_requests"), 0);
    assert_eq!(count(&env, "activity"), activity);
}

#[test]
fn acknowledged_ids_create() {
    let env = setup();
    let id = safari(&env, None);
    let blocker = human_task(&env, "Unrelated blocker", "", None);
    let out = env
        .svc
        .create_task_checked(
            &bot(),
            new_task(BOUNCE, "", None, None),
            Some((CheckRole::Done, check_def())),
            vec![BlockerRef::Task(blocker)],
            Some("https://github.com/o/r/pull/3".into()),
            // 999 is not a candidate: ignored.
            &[id, 999],
        )
        .unwrap();
    let CreateOutcome::Created(t, Some(_check)) = out else {
        panic!("expected a created task with its check, got {out:?}");
    };
    assert_eq!(t.pr_url.as_deref(), Some("https://github.com/o/r/pull/3"));
    let detail = env.svc.get_task(&Actor::Human, t.id).unwrap();
    assert_eq!(detail.blockers.len(), 1);
    let activity = env.store.tx(|tx| tdb::list_activity(tx, t.id)).unwrap();
    let actions: Vec<&str> = activity.iter().map(|a| a.action.as_str()).collect();
    let created = actions.iter().position(|a| *a == "created").unwrap();
    assert_eq!(actions[created + 1], "duplicates_checked");
    let entry = &activity[created + 1];
    assert_eq!(entry.after, Some(json!({ "ids": [id] })));
    assert_eq!(entry.actor, bot());
}

#[test]
fn no_candidates_logs_no_duplicates_entry() {
    let env = setup();
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    let CreateOutcome::Created(t, None) = out else {
        panic!("{out:?}")
    };
    let activity = env.store.tx(|tx| tdb::list_activity(tx, t.id)).unwrap();
    assert!(activity.iter().all(|a| a.action != "duplicates_checked"));
}

#[test]
fn retry_refuses_only_unchecked_new_candidates() {
    let env = setup();
    let first = safari(&env, None);
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    assert_eq!(candidate_ids(&out), vec![first]);
    // Created in the meantime.
    let second = human_task(&env, "Safari LoginForm loses auth cookie", "", None);
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[first]);
    assert_eq!(candidate_ids(&out), vec![second]);
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[first, second]);
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn at_most_five() {
    let env = setup();
    for _ in 0..7 {
        safari(&env, None);
    }
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    assert_eq!(candidate_ids(&out).len(), 5);
}

#[test]
fn human_and_system_never_refused() {
    let env = setup();
    safari(&env, None);
    for actor in [Actor::Human, Actor::System] {
        let out = env
            .svc
            .create_task_checked(
                &actor,
                new_task(BOUNCE, "", None, None),
                None,
                vec![],
                None,
                &[],
            )
            .unwrap();
        assert!(
            matches!(out, CreateOutcome::Created(..)),
            "{actor:?}: {out:?}"
        );
    }
}

#[test]
fn similar_tasks_excludes_itself_and_caps_at_three() {
    let env = setup();
    for _ in 0..4 {
        safari(&env, None);
    }
    let id = human_task(&env, BOUNCE, "", None);
    let similar = env.svc.similar_tasks(&Actor::Human, id).unwrap();
    assert_eq!(similar.len(), 3);
    assert!(similar.iter().all(|c| c.id != id));
    let lone = human_task(&env, "Update CI cache key", "", None);
    assert!(env
        .svc
        .similar_tasks(&Actor::Human, lone)
        .unwrap()
        .is_empty());
}

#[test]
fn edits_and_deletes_keep_the_index_in_sync() {
    let env = setup();
    let id = human_task(&env, "Update CI cache key", "", None);
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                title: Some("Fix Safari login redirect loop".into()),
                notes: Some("LoginForm auth".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    assert_eq!(candidate_ids(&out), vec![id]);
    env.svc.delete_task(&Actor::Human, id).unwrap();
    let out = agent_create(&env, new_task(BOUNCE, "", None, None), &[]);
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn migration_backfills_existing_tasks() {
    let dir = std::env::temp_dir().join(format!("dotic-mig011-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    let store = Store::open_at_version(&path, 10).unwrap();
    store
        .tx(|tx| {
            tx.execute(
                "INSERT INTO tasks (title, notes, status, agent_policy, tags, created_by, created_at, updated_at) \
                 VALUES ('Fix Safari login redirect loop', 'LoginForm auth', 'open', 'human_only', '[]', 'human', ?1, ?1)",
                [t0().to_rfc3339()],
            )?;
            Ok(())
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    let store = Arc::new(store);
    let svc = Service::new(store, Arc::new(FakeClock::new(t0())));
    let out = svc
        .create_task_checked(
            &bot(),
            new_task(BOUNCE, "", None, None),
            None,
            vec![],
            None,
            &[],
        )
        .unwrap();
    assert_eq!(candidate_ids(&out).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// Realistic notes (fix round 1, ruling R4).

const PATH_NOTES: &str = "Seen while editing crates/dotic-core/src/service.rs: the error \
     shows up when the test suite runs; see line 1204 and issue 88.";

#[test]
fn shared_paths_and_domain_words_in_notes_do_not_match() {
    let env = setup();
    human_task(&env, "Rename launcher column", PATH_NOTES, Some("app"));
    human_task(
        &env,
        "Speed up scheduler tick",
        "Profile crates/dotic-core/src/service.rs; one test has an error budget.",
        Some("app"),
    );
    let out = agent_create(
        &env,
        new_task("Add retry to webhook sender", PATH_NOTES, Some("app"), None),
        &[],
    );
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn an_inflection_pair_is_one_shared_word() {
    let env = setup();
    human_task(&env, "Fix redirect", "", None);
    let out = agent_create(
        &env,
        new_task("Handle redirects", "The redirect needs logging", None, None),
        &[],
    );
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn a_prefix_pair_is_one_shared_word() {
    let env = setup();
    human_task(&env, "Fix login button", "", None);
    // "log"* and "login"* would both match "login": one word, counted once.
    let out = agent_create(&env, new_task("Log page", "Login flow", None, None), &[]);
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn stems_do_not_match_as_open_prefixes() {
    let env = setup();
    human_task(&env, "Author Safari page", "", None);
    let out = agent_create(&env, new_task("Auth Safari", "", None, None), &[]);
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn notes_alone_are_not_enough() {
    let env = setup();
    human_task(&env, "Update CI cache key", "", None);
    let out = agent_create(
        &env,
        new_task(
            "Rename launcher column",
            "Unrelated to the CI cache key",
            None,
            None,
        ),
        &[],
    );
    assert!(matches!(out, CreateOutcome::Created(..)), "{out:?}");
}

#[test]
fn same_work_with_realistic_notes_matches() {
    let env = setup();
    let id = human_task(
        &env,
        "Fix Safari login redirect loop",
        "On Safari 17, LoginForm redirects back to /login after auth succeeds. Repro: \
         open ui/src/LoginForm.tsx, sign in, watch the network tab. Probably the session \
         cookie SameSite setting. The error shows in the console; add a test.",
        Some("web"),
    );
    human_task(&env, "Update CI cache key", PATH_NOTES, Some("web"));
    let out = agent_create(
        &env,
        new_task(
            BOUNCE,
            "Users report bouncing back to the sign-in page on Safari after auth. Check \
             ui/src/LoginForm.tsx and the session cookie handling; add a regression test.",
            Some("web"),
            None,
        ),
        &[],
    );
    assert_eq!(candidate_ids(&out), vec![id]);
}

#[test]
fn bad_blockers_and_pr_fail_before_the_duplicate_check() {
    let env = setup();
    safari(&env, None);
    let err = env
        .svc
        .create_task_checked(
            &bot(),
            new_task(BOUNCE, "", None, None),
            None,
            vec![BlockerRef::Task(999)],
            None,
            &[],
        )
        .unwrap_err();
    assert!(err.to_string().contains("#999 does not exist"), "{err}");
    let err = env.svc.create_task_checked(
        &bot(),
        new_task(BOUNCE, "", None, None),
        None,
        vec![],
        Some("not a pr".into()),
        &[],
    );
    assert!(err.is_err(), "{err:?}");
}
