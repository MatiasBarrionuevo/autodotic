//! GitHub pull-request references and the `gh` adapter used to poll them.

use std::sync::OnceLock;
use std::time::Duration;
#[cfg(feature = "testing")]
use std::{collections::HashMap, sync::Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Utc};
use regex::Regex;
use serde::Deserialize;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::checks::runner::{run_prepared, shell, ProcessGroups};
use crate::lifecycle::PrState;
use crate::{Error, Result};

const GH_TIMEOUT: Duration = Duration::from_secs(30);

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

fn invalid(input: &str) -> Error {
    Error::Invalid(format!("not a GitHub PR: {input}"))
}

fn pr_url(owner: &str, repo: &str, n: &str) -> String {
    format!(
        "https://github.com/{}/{}/pull/{}",
        owner.to_lowercase(),
        repo.to_lowercase(),
        n
    )
}

/// `(owner, repo)` of a GitHub remote URL, if it is one.
fn github_origin(origin: &str) -> Option<(String, String)> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &R,
        r"(?i)^(?:https?://github\.com/|git@github\.com:)([^/\s]+)/([^/\s]+?)(?:\.git)?/?$",
    );
    let c = r.captures(origin.trim())?;
    Some((c[1].to_string(), c[2].to_string()))
}

/// Normalises a PR reference to `https://github.com/<owner>/<repo>/pull/<n>`
/// (lower-cased owner and repo). Bare `#n`/`n` need a GitHub `origin`.
pub fn canonical_pr(input: &str, origin: Option<&str>) -> Result<String> {
    static URL: OnceLock<Regex> = OnceLock::new();
    static SHORT: OnceLock<Regex> = OnceLock::new();
    static BARE: OnceLock<Regex> = OnceLock::new();
    let t = input.trim();
    if let Some(c) = re(
        &URL,
        r"(?i)^https?://github\.com/([^/\s]+)/([^/\s]+)/pull/(\d+)(?:[/?#].*)?$",
    )
    .captures(t)
    {
        return Ok(pr_url(&c[1], &c[2], &c[3]));
    }
    if let Some(c) = re(&SHORT, r"^([\w.-]+)/([\w.-]+)#(\d+)$").captures(t) {
        return Ok(pr_url(&c[1], &c[2], &c[3]));
    }
    if let Some(c) = re(&BARE, r"^#?(\d+)$").captures(t) {
        if let Some((o, r)) = origin.and_then(github_origin) {
            return Ok(pr_url(&o, &r, &c[1]));
        }
    }
    Err(invalid(input))
}

/// `o/r#n` for a canonical PR URL (the input unchanged if it is not one).
pub fn short_pr(url: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    match re(&R, r"^https://github\.com/([^/]+)/([^/]+)/pull/(\d+)$").captures(url) {
        Some(c) => format!("{}/{}#{}", &c[1], &c[2], &c[3]),
        None => url.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockerRef {
    Task(i64),
    Pr(String),
}

/// `#30`/`30` is a task; any other PR form is a canonical PR URL.
pub fn parse_blocker_ref(input: &str) -> Result<BlockerRef> {
    static BARE: OnceLock<Regex> = OnceLock::new();
    if let Some(c) = re(&BARE, r"^#?(\d+)$").captures(input.trim()) {
        if let Ok(n) = c[1].parse() {
            return Ok(BlockerRef::Task(n));
        }
    }
    canonical_pr(input, None).map(BlockerRef::Pr)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhPr {
    pub state: PrState,
    pub is_draft: bool,
    pub merged_at: Option<DateTime<Utc>>,
}

/// Looks up a pull request; a trait so callers can fake it.
#[async_trait]
pub trait Gh: Send + Sync {
    async fn pr_view(&self, url: &str) -> std::result::Result<GhPr, String>;
}

/// Runs `$SHELL -lc 'gh "$@"' gh pr view <url> --json …`; the URL is a
/// separate process argument, never interpolated into shell text.
#[derive(Debug, Clone, Default)]
pub struct ShellGh {
    shell: Option<String>,
}

impl ShellGh {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `shell` instead of the `$SHELL` lookup (for tests).
    pub fn with_shell(shell: impl Into<String>) -> Self {
        Self {
            shell: Some(shell.into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhJson {
    state: String,
    #[serde(default)]
    is_draft: bool,
    merged_at: Option<DateTime<Utc>>,
}

#[async_trait]
impl Gh for ShellGh {
    async fn pr_view(&self, url: &str) -> std::result::Result<GhPr, String> {
        let mut cmd = Command::new(self.shell.clone().unwrap_or_else(shell));
        cmd.arg("-lc")
            .arg("gh \"$@\"")
            .arg("gh")
            .args(["pr", "view", url, "--json", "state,isDraft,mergedAt"])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        let (o, _) = run_prepared(
            cmd,
            GH_TIMEOUT,
            CancellationToken::new(),
            &ProcessGroups::default(),
        )
        .await;
        if o.timed_out {
            return Err("timed out".into());
        }
        if o.exit_code != Some(0) {
            return Err(o
                .stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("gh failed (exit {:?})", o.exit_code)));
        }
        let j: GhJson = serde_json::from_str(o.stdout.trim())
            .map_err(|e| format!("unexpected gh output: {e}"))?;
        let state = match j.state.as_str() {
            "OPEN" => PrState::Open,
            "MERGED" => PrState::Merged,
            "CLOSED" => PrState::Closed,
            other => return Err(format!("unknown PR state: {other}")),
        };
        Ok(GhPr {
            state,
            is_draft: j.is_draft,
            // Some gh versions report "never merged" as the zero time.
            merged_at: j.merged_at.filter(|t| t.year() > 1),
        })
    }
}

/// Scripted `Gh`: results per URL, plus a log of every URL asked about.
#[cfg(feature = "testing")]
#[derive(Default)]
pub struct FakeGh {
    results: Mutex<HashMap<String, std::result::Result<GhPr, String>>>,
    calls: Mutex<Vec<String>>,
}

#[cfg(feature = "testing")]
impl FakeGh {
    pub fn set(&self, url: &str, result: std::result::Result<GhPr, String>) {
        self.results.lock().unwrap().insert(url.to_string(), result);
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[cfg(feature = "testing")]
#[async_trait]
impl Gh for FakeGh {
    async fn pr_view(&self, url: &str) -> std::result::Result<GhPr, String> {
        self.calls.lock().unwrap().push(url.to_string());
        self.results
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err(format!("no scripted result for {url}")))
    }
}

/// True if a launcher command could let the agent merge pull requests: it
/// skips permissions, grants unscoped `Bash`, or grants a `gh` command beyond
/// the read-only/create set.
pub fn can_merge_prs(command: &str) -> bool {
    if command.contains("--dangerously-skip-permissions") {
        return true;
    }
    static FLAG: OnceLock<Regex> = OnceLock::new();
    let flag = re(
        &FLAG,
        r#"--(?:allowedTools|allowed-tools)[ =]+(?:"([^"]*)"|'([^']*)'|(\S+))"#,
    );
    flag.captures_iter(command).any(|c| {
        let list = c
            .get(1)
            .or(c.get(2))
            .or(c.get(3))
            .map_or("", |m| m.as_str());
        grants(list).into_iter().any(|g| grant_can_merge(&g))
    })
}

/// Splits a tool list on commas and whitespace outside parentheses.
fn grants(list: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth) = (Vec::new(), String::new(), 0i32);
    for ch in list.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' | ' ' | '\t' | '\n' if depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn grant_can_merge(grant: &str) -> bool {
    if grant == "Bash" {
        return true;
    }
    let Some(inner) = grant
        .strip_prefix("Bash(")
        .and_then(|g| g.strip_suffix(')'))
    else {
        return false;
    };
    let inner = inner.trim();
    if inner == "*" || inner == ":*" {
        return true;
    }
    if inner != "gh" && !inner.starts_with("gh ") && !inner.starts_with("gh:") {
        return false;
    }
    let prefix = inner.trim_end_matches('*').trim_end_matches(':').trim();
    !["gh pr create", "gh pr view", "gh pr list", "gh pr diff"]
        .iter()
        .any(|safe| prefix == *safe || prefix.starts_with(&format!("{safe} ")))
}
