use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::Error;

fn def(schedule: Schedule) -> CheckDef {
    CheckDef {
        command: None,
        working_dir: None,
        schedule: Some(schedule),
        conditions: vec![],
        combinator: Combinator::All,
        notify_mode: NotifyMode::Always,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

#[test]
fn interval_next_run_is_after_plus_every() {
    let after = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
    let n = next_run(&Schedule::Interval { every_secs: 300 }, after).unwrap();
    assert_eq!(n, after + Duration::seconds(300));
}

#[test]
fn cron_next_run_every_15_min() {
    let after: DateTime<Utc> = Local
        .with_ymd_and_hms(2026, 6, 15, 10, 7, 0)
        .unwrap()
        .with_timezone(&Utc);
    let want: DateTime<Utc> = Local
        .with_ymd_and_hms(2026, 6, 15, 10, 15, 0)
        .unwrap()
        .with_timezone(&Utc);
    let n = next_run(
        &Schedule::Cron {
            expr: "*/15 * * * *".into(),
        },
        after,
    )
    .unwrap();
    assert_eq!(n, want);
    // strictly after: exactly on a slot moves to the next one
    let on_slot = next_run(
        &Schedule::Cron {
            expr: "*/15 * * * *".into(),
        },
        want,
    )
    .unwrap();
    assert_eq!(on_slot, want + Duration::minutes(15));
}

#[test]
fn once_in_past_is_none() {
    let at = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
    let s = Schedule::Once { at };
    assert_eq!(next_run(&s, at - Duration::seconds(1)), Some(at));
    assert_eq!(next_run(&s, at), None);
    assert_eq!(next_run(&s, at + Duration::hours(1)), None);
}

#[test]
fn validate_rejects_bad_regex_cron_and_short_interval() {
    assert!(validate(&def(Schedule::Interval { every_secs: 60 }), CheckRole::Done).is_ok());
    let bad = |d: CheckDef| matches!(validate(&d, CheckRole::Done), Err(Error::Invalid(_)));
    assert!(bad(def(Schedule::Interval { every_secs: 59 })));
    assert!(bad(def(Schedule::Cron {
        expr: "not a cron".into()
    })));
    let mut d = def(Schedule::Cron {
        expr: "*/15 * * * *".into(),
    });
    assert!(validate(&d, CheckRole::Done).is_ok());
    d.conditions = vec![Condition::Regex {
        pattern: "(".into(),
    }];
    assert!(bad(d.clone()));
    d.conditions = vec![Condition::Number {
        pattern: "[".into(),
        op: CmpOp::Gt,
        value: 1.0,
    }];
    assert!(bad(d.clone()));
    d.conditions = vec![];
    d.timeout_secs = 0;
    assert!(bad(d.clone()));
    d.timeout_secs = 3601;
    assert!(bad(d.clone()));
    d.timeout_secs = 3600;
    assert!(validate(&d, CheckRole::Done).is_ok());
}

#[test]
fn validate_rejects_non_finite_number_value() {
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut d = def(Schedule::Interval { every_secs: 60 });
        d.conditions = vec![Condition::Number {
            pattern: r"(\d+)".into(),
            op: CmpOp::Gt,
            value: v,
        }];
        assert!(
            matches!(validate(&d, CheckRole::Done), Err(Error::Invalid(_))),
            "{v}"
        );
    }
}
