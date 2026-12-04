//! Duplicate candidates: the open (or recently done) tasks that look like
//! the same work as a task an agent is about to create. An agent's create is
//! refused until it acknowledges every candidate by id; the agent judges
//! whether the work is really the same. Also the "Similar:" hint after
//! quick add.
//!
//! The matching rule (ruling R4):
//! - The new task's title and notes are split into words; stop words, words
//!   under 3 letters and numbers are dropped. Each word becomes its porter
//!   stem (the same tokenizer as the index, so "redirects" is "redirect").
//! - Repeated stems count once. Title stems are all kept; notes add at most
//!   [`MAX_NOTE_TERMS`] more. When one kept stem is a prefix of another
//!   ("log" and "login"), only the shorter is kept, and it then matches as a
//!   prefix, so the pair counts as one shared word.
//! - Other stems match exactly (`auth` doesn't match "author").
//! - A task is a candidate when it shares at least [`MIN_SHARED_TERMS`] of
//!   these stems in its title, notes or out of scope, and at least one of
//!   them comes from the new task's title; or when it has the same ticket.
//! - Scope: the new task's project (any project when it has none);
//!   same-ticket tasks from any project. Status: open, in progress,
//!   awaiting review, or done within [`DONE_WINDOW`].
//! - Order: same ticket first, then bm25. Only the top [`MAX_CANDIDATES`]
//!   are listed; acknowledging those lets the retry create the task even if
//!   more tasks matched.

use super::{build_new_task, lifecycle, Service};
use crate::checks::{Check, CheckDef, CheckRole};
use crate::perms::{authorize, Action};
use crate::prs::BlockerRef;
use crate::store::tasks as db;
use crate::{ActivityEntry, Actor, Result, Status, Task};
use chrono::{DateTime, Duration, Utc};
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};

/// Most candidates an agent's create lists.
pub const MAX_CANDIDATES: usize = 5;
/// Most similar tasks shown after quick add.
pub const MAX_SIMILAR: usize = 3;
/// A text match needs this many distinct shared words: one common word
/// (say "fix") is not enough.
pub const MIN_SHARED_TERMS: usize = 2;
/// Done tasks updated within this window are still candidates.
pub const DONE_WINDOW: Duration = Duration::days(14);
/// Stems the notes add to the title's (first ones first); title stems
/// are always kept.
pub const MAX_NOTE_TERMS: usize = 20;
/// Scratch tables for stemming and for reading the index's stems: temp, so
/// they are never stored.
const SCRATCH: &str = "
    CREATE VIRTUAL TABLE IF NOT EXISTS temp.dup_probe
        USING fts5(body, tokenize='porter unicode61 remove_diacritics 2');
    CREATE VIRTUAL TABLE IF NOT EXISTS temp.dup_probe_terms
        USING fts5vocab(temp, dup_probe, instance);
    CREATE VIRTUAL TABLE IF NOT EXISTS temp.tasks_fts_terms
        USING fts5vocab(main, tasks_fts, instance);
";

const STOP_WORDS_EN: &[&str] = &[
    "about", "after", "all", "also", "and", "any", "are", "before", "but", "can", "could", "does",
    "for", "from", "had", "has", "have", "how", "into", "its", "just", "not", "now", "only", "our",
    "out", "should", "some", "than", "that", "the", "their", "them", "then", "there", "these",
    "they", "this", "those", "was", "were", "what", "when", "where", "which", "while", "who",
    "why", "will", "with", "would", "you", "your",
];

const STOP_WORDS_ES: &[&str] = &[
    "algo", "como", "con", "cuando", "del", "desde", "donde", "esa", "esas", "ese", "eso", "esos",
    "esta", "estas", "este", "esto", "estos", "hay", "las", "los", "mas", "más", "muy", "para",
    "pero", "por", "que", "qué", "sin", "sobre", "son", "sus", "también", "tambien", "una", "unas",
    "uno", "unos",
];

/// A task that may be the same work as the one being created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateCandidate {
    pub id: i64,
    pub title: String,
    pub status: Status,
    pub project: Option<String>,
    pub ticket: Option<String>,
}

impl From<&Task> for DuplicateCandidate {
    fn from(t: &Task) -> Self {
        DuplicateCandidate {
            id: t.id,
            title: t.title.clone(),
            status: t.status,
            project: t.project.clone(),
            ticket: t.ticket.clone(),
        }
    }
}

/// What [`Service::create_task_checked`] did. A refusal lists at most
/// [`MAX_CANDIDATES`] (the best ones); acknowledging those is enough for the
/// retry to create the task, even if more tasks matched.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum CreateOutcome {
    Created(Task, Option<Check>),
    /// Nothing was written: these candidates weren't acknowledged.
    PossibleDuplicates(Vec<DuplicateCandidate>),
}

impl Service {
    /// [`Service::create_task_full`] with the duplicate check: an agent's
    /// create is refused, writing nothing, while any candidate isn't in
    /// `checked_duplicates` (ids that aren't candidates are ignored). The
    /// acknowledged candidates are logged as `duplicates_checked` right
    /// after `created`. Humans and the system are never checked.
    #[allow(clippy::too_many_arguments)]
    pub fn create_task_checked(
        &self,
        actor: &Actor,
        mut input: super::NewTask,
        check: Option<(CheckRole, CheckDef)>,
        blockers: Vec<BlockerRef>,
        pr_url: Option<String>,
        checked_duplicates: &[i64],
    ) -> Result<CreateOutcome> {
        let pr_url = lifecycle::prepare_full(&check, pr_url)?;
        let owner = self.prepare_new(actor, &mut input)?;
        let now = self.clock.now();
        self.store.tx(|tx| {
            let t = build_new_task(tx, actor, input, now, owner.as_deref())?;
            // Bad input is reported before any duplicate refusal.
            lifecycle::check_new_blockers(tx, &blockers)?;
            let mut acknowledged = Vec::new();
            if matches!(actor, Actor::Agent(_)) {
                let (ack, unchecked): (Vec<_>, Vec<_>) = candidates(tx, &t, now, MAX_CANDIDATES)?
                    .into_iter()
                    .partition(|c| checked_duplicates.contains(&c.id));
                if !unchecked.is_empty() {
                    return Ok(CreateOutcome::PossibleDuplicates(unchecked));
                }
                acknowledged = ack.into_iter().map(|c| c.id).collect();
                acknowledged.sort_unstable();
            }
            let (t, c) = lifecycle::write_full(
                tx,
                actor,
                t,
                now,
                owner.as_deref(),
                pr_url,
                &blockers,
                check,
                &acknowledged,
            )?;
            Ok(CreateOutcome::Created(t, c))
        })
    }

    /// Up to [`MAX_SIMILAR`] candidates for an existing task (itself
    /// excluded), for the hint after quick add.
    pub fn similar_tasks(&self, actor: &Actor, task_id: i64) -> Result<Vec<DuplicateCandidate>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let t = super::load(tx, task_id)?;
            authorize(actor, Some(&t), &Action::Read, now)?;
            candidates(tx, &t, now, MAX_SIMILAR)
        })
    }
}

/// Logs the candidates an agent acknowledged when creating `task_id`.
pub(super) fn log_checked(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    ids: &[i64],
    now: DateTime<Utc>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(task_id),
            actor: actor.clone(),
            action: "duplicates_checked".into(),
            before: None,
            after: Some(json!({ "ids": ids })),
            at: now,
        },
    )?;
    Ok(())
}

/// A search stem of the new task.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    stem: String,
    /// From the new task's title (or absorbed a title stem).
    title: bool,
    /// Matches any stem it starts with: it absorbed a longer query stem.
    prefix: bool,
}

/// The search words of `text`, lowercased: no stop words, nothing under 3
/// letters, no numbers.
fn words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| {
            w.chars().count() >= 3
                && !w.chars().all(char::is_numeric)
                && !STOP_WORDS_EN.contains(&w.as_str())
                && !STOP_WORDS_ES.contains(&w.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The porter stems of `text`'s search words, in order, as the index
/// tokenizes them.
fn stems(tx: &Transaction, text: &str) -> Result<Vec<String>> {
    tx.execute_batch(SCRATCH)?;
    tx.execute("DELETE FROM temp.dup_probe", [])?;
    tx.execute(
        "INSERT INTO temp.dup_probe(rowid, body) VALUES (1, ?1)",
        [words(text)],
    )?;
    let out = tx
        .prepare("SELECT term FROM temp.dup_probe_terms ORDER BY offset")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tx.execute("DELETE FROM temp.dup_probe", [])?;
    Ok(out)
}

/// The query: distinct title stems, then at most [`MAX_NOTE_TERMS`] new
/// notes stems; a stem with a shorter kept stem as its prefix folds into it
/// (which then matches as a prefix, and is a title stem if either was).
fn query_terms(title: Vec<String>, notes: Vec<String>) -> Vec<Term> {
    let mut seen = HashSet::new();
    let mut all: Vec<Term> = Vec::new();
    for s in title {
        if seen.insert(s.clone()) {
            all.push(Term {
                stem: s,
                title: true,
                prefix: false,
            });
        }
    }
    let mut from_notes = 0;
    for s in notes {
        if from_notes < MAX_NOTE_TERMS && seen.insert(s.clone()) {
            all.push(Term {
                stem: s,
                title: false,
                prefix: false,
            });
            from_notes += 1;
        }
    }
    // Shortest first, so a prefix is kept before the stems it absorbs.
    let mut by_len = all.clone();
    by_len.sort_by_key(|t| t.stem.chars().count());
    let mut kept: Vec<Term> = Vec::new();
    for t in by_len {
        match kept.iter_mut().find(|k| t.stem.starts_with(&k.stem)) {
            Some(k) => {
                k.prefix = true;
                k.title |= t.title;
            }
            None => kept.push(t),
        }
    }
    // Back to query order.
    all.into_iter()
        .filter_map(|t| kept.iter().find(|k| k.stem == t.stem).cloned())
        .collect()
}

/// Up to `limit` candidates for `t` (excluding `t` itself when it has an id).
fn candidates(
    tx: &Transaction,
    t: &Task,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<DuplicateCandidate>> {
    let terms = query_terms(stems(tx, &t.title)?, stems(tx, &t.notes)?);
    // Per task: how many query stems it shares, and whether one is a title stem.
    let mut shared: HashMap<i64, (usize, bool)> = HashMap::new();
    {
        let mut exact =
            tx.prepare("SELECT DISTINCT doc FROM temp.tasks_fts_terms WHERE term = ?1")?;
        let mut prefixed = tx.prepare(
            "SELECT DISTINCT doc FROM temp.tasks_fts_terms WHERE term >= ?1 AND term < ?2",
        )?;
        for term in &terms {
            let ids = if term.prefix {
                let upper = format!("{}\u{10FFFF}", term.stem);
                prefixed
                    .query_map([&term.stem, &upper], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                exact
                    .query_map([&term.stem], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for id in ids {
                let e = shared.entry(id).or_default();
                e.0 += 1;
                e.1 |= term.title;
            }
        }
    }
    shared.retain(|_, (n, title)| *n >= MIN_SHARED_TERMS && *title);
    let mut score: HashMap<i64, f64> = HashMap::new();
    if !shared.is_empty() {
        let any = terms
            .iter()
            .map(|w| match w.prefix {
                true => format!("\"{}\"*", w.stem),
                false => format!("\"{}\"", w.stem),
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut stmt =
            tx.prepare("SELECT rowid, bm25(tasks_fts) FROM tasks_fts WHERE tasks_fts MATCH ?1")?;
        let rows = stmt.query_map([any], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))?;
        for row in rows {
            let (id, s) = row?;
            if shared.contains_key(&id) {
                score.insert(id, s);
            }
        }
    }
    let mut same_ticket = HashSet::new();
    if let Some(ticket) = &t.ticket {
        let mut stmt = tx.prepare("SELECT id FROM tasks WHERE ticket = ?1")?;
        for id in stmt.query_map([ticket], |r| r.get::<_, i64>(0))? {
            same_ticket.insert(id?);
        }
    }

    let project = t
        .project
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let mut found = Vec::new();
    for id in shared
        .keys()
        .chain(same_ticket.iter())
        .copied()
        .collect::<HashSet<_>>()
    {
        if id == t.id {
            continue;
        }
        let Some(c) = db::get_task(tx, id)? else {
            continue;
        };
        let live = match c.status {
            Status::Open | Status::InProgress | Status::AwaitingReview => true,
            Status::Done => c.updated_at >= now - DONE_WINDOW,
            Status::Cancelled => false,
        };
        let ticketed = same_ticket.contains(&id);
        let in_scope =
            ticketed || project.is_none_or(|p| c.project.as_deref().map(str::trim) == Some(p));
        if live && in_scope {
            // bm25 is lower for better matches; a stem the OR query misses
            // (or a ticket-only match) sorts after the scored ones.
            let s = score.get(&id).copied().unwrap_or(f64::INFINITY);
            found.push((!ticketed, s, id, c));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    Ok(found
        .iter()
        .take(limit)
        .map(|(.., c)| DuplicateCandidate::from(c))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{query_terms, words, Term, MAX_NOTE_TERMS};

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    fn term(stem: &str, title: bool, prefix: bool) -> Term {
        Term {
            stem: stem.into(),
            title,
            prefix,
        }
    }

    #[test]
    fn words_drop_stop_words_short_words_and_numbers() {
        assert_eq!(
            words("Fix the CI cache in /login, para el 2026 cache del login 404"),
            "fix cache login cache login"
        );
    }

    #[test]
    fn repeats_count_once_and_prefixes_fold() {
        assert_eq!(
            query_terms(v(&["login", "redirect"]), v(&["redirect", "log", "safari"])),
            vec![
                term("redirect", true, false),
                term("log", true, true),
                term("safari", false, false),
            ]
        );
    }

    #[test]
    fn notes_add_at_most_twenty_stems() {
        let notes: Vec<String> = (0..30).map(|i| format!("word{i}x")).collect();
        let t = query_terms(v(&["title"]), notes);
        assert_eq!(t.len(), 1 + MAX_NOTE_TERMS);
        assert!(t[0].title && t[1..].iter().all(|t| !t.title));
    }
}
