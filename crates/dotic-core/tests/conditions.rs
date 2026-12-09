use dotic_core::checks::*;

fn out(code: Option<i32>, stdout: &str, stderr: &str) -> RunOutput {
    RunOutput {
        exit_code: code,
        stdout: stdout.into(),
        stderr: stderr.into(),
        timed_out: false,
        truncated: false,
    }
}

#[test]
fn exit_code_ne_zero_matches_failure() {
    let c = [Condition::ExitCode {
        op: CmpOp::Ne,
        value: 0,
    }];
    assert!(evaluate(&c, Combinator::All, &out(Some(1), "", "")));
    assert!(!evaluate(&c, Combinator::All, &out(Some(0), "", "")));
}

#[test]
fn number_extracts_first_capture() {
    let c = [Condition::Number {
        pattern: r"(\d+)".into(),
        op: CmpOp::Gt,
        value: 90.0,
    }];
    assert!(evaluate(&c, Combinator::All, &out(Some(0), "Use% 93", "")));
    assert!(!evaluate(&c, Combinator::All, &out(Some(0), "Use% 50", "")));
}

#[test]
fn number_without_capture_is_false() {
    let c = [Condition::Number {
        pattern: r"\d+".into(),
        op: CmpOp::Gt,
        value: 90.0,
    }];
    assert!(!evaluate(&c, Combinator::All, &out(Some(0), "Use% 93", "")));
    let c = [Condition::Number {
        pattern: r"(\d+)".into(),
        op: CmpOp::Gt,
        value: 90.0,
    }];
    assert!(!evaluate(
        &c,
        Combinator::All,
        &out(Some(0), "no digits", "")
    ));
}

#[test]
fn contains_and_regex_search_stdout_then_stderr() {
    let o = out(Some(0), "hello", "boom");
    assert!(evaluate(
        &[Condition::Contains {
            text: "boom".into()
        }],
        Combinator::All,
        &o
    ));
    assert!(evaluate(
        &[Condition::Regex {
            pattern: "o+m".into()
        }],
        Combinator::All,
        &o
    ));
    assert!(!evaluate(
        &[Condition::Contains {
            text: "nope".into()
        }],
        Combinator::All,
        &o
    ));
    assert!(!evaluate(
        &[Condition::Regex {
            pattern: "(".into()
        }],
        Combinator::All,
        &o
    ));
}

#[test]
fn all_vs_any_combinator() {
    let c = [
        Condition::ExitCode {
            op: CmpOp::Eq,
            value: 0,
        },
        Condition::Contains {
            text: "missing".into(),
        },
    ];
    let o = out(Some(0), "ok", "");
    assert!(!evaluate(&c, Combinator::All, &o));
    assert!(evaluate(&c, Combinator::Any, &o));
    assert!(evaluate(&[], Combinator::All, &o));
    assert!(evaluate(&[], Combinator::Any, &o));
}

/// A run that timed out or failed to start counts as "not equal" to any
/// exit code: only `Ne` matches, every other `ExitCode` op is false.
#[test]
fn timed_out_run_fails_exit_code_conditions() {
    let mut timed_out_no_code = out(None, "", "");
    timed_out_no_code.timed_out = true;
    let mut timed_out_with_code = out(Some(0), "", "");
    timed_out_with_code.timed_out = true;
    let spawn_failed = out(None, "", "No such file or directory");
    for o in [timed_out_no_code, timed_out_with_code, spawn_failed] {
        for (op, want) in [
            (CmpOp::Eq, false),
            (CmpOp::Ne, true),
            (CmpOp::Gt, false),
            (CmpOp::Ge, false),
            (CmpOp::Lt, false),
            (CmpOp::Le, false),
        ] {
            assert_eq!(
                evaluate(&[Condition::ExitCode { op, value: 0 }], Combinator::All, &o),
                want,
                "{op:?} on {o:?}"
            );
        }
    }
}

#[test]
fn failed_run_matches_exit_code_ne_for_any_value() {
    let mut o = out(None, "", "");
    o.timed_out = true;
    let c = [Condition::ExitCode {
        op: CmpOp::Ne,
        value: 1,
    }];
    assert!(evaluate(&c, Combinator::All, &o));
}

fn base() -> CheckDef {
    CheckDef {
        command: Some("df -h".into()),
        working_dir: Some("/tmp".into()),
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![Condition::ExitCode {
            op: CmpOp::Ne,
            value: 0,
        }],
        combinator: Combinator::All,
        notify_mode: NotifyMode::OnMatch,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

#[test]
fn hash_changes_when_any_field_changes() {
    let h0 = def_hash(&base());
    assert_eq!(h0, def_hash(&base()));
    assert_eq!(h0.len(), 64);
    let mut variants = vec![];
    let mut d = base();
    d.command = Some("df".into());
    variants.push(d);
    let mut d = base();
    d.working_dir = None;
    variants.push(d);
    let mut d = base();
    d.schedule = Some(Schedule::Interval { every_secs: 301 });
    variants.push(d);
    let mut d = base();
    d.conditions = vec![Condition::ExitCode {
        op: CmpOp::Ne,
        value: 1,
    }];
    variants.push(d);
    let mut d = base();
    d.combinator = Combinator::Any;
    variants.push(d);
    let mut d = base();
    d.notify_mode = NotifyMode::Always;
    variants.push(d);
    let mut d = base();
    d.timeout_secs = 61;
    variants.push(d);
    for v in variants {
        assert_ne!(h0, def_hash(&v), "{v:?}");
    }
}

#[test]
fn def_json_roundtrips_with_snake_case_tags() {
    let d = base();
    let s = serde_json::to_string(&d).unwrap();
    assert!(
        s.contains(r#""type":"interval""#) && s.contains(r#""type":"exit_code""#),
        "{s}"
    );
    assert_eq!(serde_json::from_str::<CheckDef>(&s).unwrap(), d);
}

#[test]
fn non_finite_capture_is_unparsable() {
    for text in ["inf", "NaN", "-inf"] {
        let c = [Condition::Number {
            pattern: r"(\S+)".into(),
            op: CmpOp::Ne,
            value: 1.0,
        }];
        assert!(
            !evaluate(&c, Combinator::All, &out(Some(0), text, "")),
            "{text}"
        );
    }
}
