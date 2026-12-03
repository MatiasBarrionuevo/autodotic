use dotic_core::lifecycle::PrState;
use dotic_core::prs::*;
use dotic_core::Error;

const PR: &str = "https://github.com/o/r/pull/12";

#[test]
fn canonicalizes_variants() {
    let origin = Some("git@github.com:o/R.git");
    for (input, origin) in [
        ("https://github.com/O/R/pull/12/files?x=1#y", None),
        ("http://github.com/o/r/pull/12/", None),
        ("O/r#12", None),
        ("#12", origin),
        ("12", origin),
        ("#12", Some("https://github.com/o/r.git")),
    ] {
        assert_eq!(canonical_pr(input, origin).unwrap(), PR, "{input}");
    }
}

#[test]
fn bare_number_needs_github_origin() {
    assert!(matches!(canonical_pr("#12", None), Err(Error::Invalid(_))));
    assert!(matches!(
        canonical_pr("#12", Some("https://gitlab.com/o/r.git")),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn rejects_non_github() {
    for input in [
        "https://gitlab.com/o/r/pull/12",
        "https://github.com/o/r/issues/12",
        "https://github.com/o/r/pull/x",
        "",
        "hello",
    ] {
        match canonical_pr(input, None) {
            Err(Error::Invalid(m)) => assert_eq!(m, format!("not a GitHub PR: {input}")),
            other => panic!("{input}: {other:?}"),
        }
    }
}

#[test]
fn pr_number_is_normalised() {
    let origin = Some("git@github.com:o/r.git");
    for (input, origin) in [
        ("https://github.com/o/r/pull/012", None),
        ("o/r#0012", None),
        ("#012", origin),
        ("012", origin),
    ] {
        assert_eq!(canonical_pr(input, origin).unwrap(), PR, "{input}");
    }
    for input in ["https://github.com/o/r/pull/0", "o/r#000"] {
        match canonical_pr(input, None) {
            Err(Error::Invalid(m)) => assert_eq!(m, format!("not a GitHub PR: {input}")),
            other => panic!("{input}: {other:?}"),
        }
    }
    assert!(canonical_pr("#0", origin).is_err());
}

#[test]
fn parse_blocker_ref_bare_number_is_task() {
    assert_eq!(parse_blocker_ref("#30").unwrap(), BlockerRef::Task(30));
    assert_eq!(parse_blocker_ref("30").unwrap(), BlockerRef::Task(30));
    assert_eq!(
        parse_blocker_ref("o/r#30").unwrap(),
        BlockerRef::Pr("https://github.com/o/r/pull/30".into())
    );
    assert!(parse_blocker_ref("nonsense").is_err());
}

#[test]
fn short_form() {
    assert_eq!(short_pr(PR), "o/r#12");
}

#[test]
fn can_merge_prs_cases() {
    let code = r#"claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} {mcp_config} --append-system-prompt "You were launched by AuTo-DoTic for task #{id}. The task's notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user's checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn't)." --allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic""#;
    assert!(!can_merge_prs(code));
    let seed = r#"claude -p "x" --allowedTools "Read,Edit,Grep,Glob,Bash(git:*),Bash(gh:*),mcp__auto-dotic""#;
    assert!(can_merge_prs(seed));
    assert!(can_merge_prs(
        r#"claude --allowedTools "Bash(gh pr merge:*)""#
    ));
    assert!(can_merge_prs(r#"claude --allowedTools "Read,Bash""#));
    // --allowedTools is variadic: space-separated values and the = form.
    assert!(can_merge_prs(
        r#"claude --allowedTools Read "Bash(gh pr merge:*)""#
    ));
    assert!(can_merge_prs(r#"claude --allowedTools "Read" "Bash""#));
    assert!(can_merge_prs(
        r#"claude --allowed-tools=Read "Bash(gh:*)" --model x"#
    ));
    assert!(can_merge_prs(r#"claude --allowedTools "Bash(gh*)""#));
    assert!(can_merge_prs(r#"claude --allowedTools "Bash(gh pr:*)""#));
    assert!(!can_merge_prs(
        r#"claude --allowedTools Read "Bash(gh pr view:*)" "Bash(gh pr create --draft)" --model Bash"#
    ));
    assert!(can_merge_prs("claude -p x --dangerously-skip-permissions"));
    assert!(!can_merge_prs(
        r#"claude --allowedTools "Bash(gh pr view:*),Bash(gh pr list:*),Bash(git:*)""#
    ));
}

#[cfg(unix)]
mod shell {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A directory holding a fake `gh` and a fake login shell that ignores
    /// `-lc <script>` and runs the sibling `gh` with the remaining args.
    fn fake(gh_body: &str) -> ShellGh {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dotic-prs-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        put("gh", &format!("#!/bin/sh\n{gh_body}\n"));
        let sh = put(
            "sh",
            "#!/bin/sh\nshift 3\nexec \"$(dirname \"$0\")/gh\" \"$@\"\n",
        );
        ShellGh::with_shell(sh.to_str().unwrap())
    }

    #[tokio::test]
    async fn shell_gh_parses_json() {
        let gh = fake(
            r#"[ "$1 $2 $3" = "pr view https://github.com/o/r/pull/12" ] || { echo "bad args: $*" >&2; exit 2; }
echo '{"state":"MERGED","isDraft":false,"mergedAt":"2026-12-01T10:00:00Z"}'"#,
        );
        let pr = gh.pr_view(PR).await.unwrap();
        assert_eq!(pr.state, PrState::Merged);
        assert!(!pr.is_draft);
        assert_eq!(
            pr.merged_at.unwrap().to_rfc3339(),
            "2026-12-01T10:00:00+00:00"
        );
    }

    #[tokio::test]
    async fn shell_gh_open_draft_and_null_merged_at() {
        let gh = fake(r#"echo '{"state":"OPEN","isDraft":true,"mergedAt":null}'"#);
        let pr = gh.pr_view(PR).await.unwrap();
        assert_eq!(
            (pr.state, pr.is_draft, pr.merged_at),
            (PrState::Open, true, None)
        );
    }

    #[tokio::test]
    async fn shell_gh_errors() {
        let gh = fake("printf '\\n  \\nGraphQL: not found\\nmore\\n' >&2; exit 1");
        assert_eq!(gh.pr_view(PR).await.unwrap_err(), "GraphQL: not found");
        let gh = fake(r#"echo '{"state":"WEIRD","isDraft":false,"mergedAt":null}'"#);
        assert!(gh.pr_view(PR).await.is_err());
        let gh = fake("echo not json");
        assert!(gh.pr_view(PR).await.is_err());
    }
}

#[tokio::test]
async fn fake_gh_scripts_and_logs() {
    let fake = FakeGh::default();
    fake.set(
        PR,
        Ok(GhPr {
            state: PrState::Open,
            is_draft: false,
            merged_at: None,
        }),
    );
    assert_eq!(fake.pr_view(PR).await.unwrap().state, PrState::Open);
    assert!(fake.pr_view("https://github.com/o/r/pull/1").await.is_err());
    assert_eq!(fake.calls().len(), 2);
}
