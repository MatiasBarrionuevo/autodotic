//! Duplicate candidates: the open (or recently done) tasks that look like
//! the same work as a task an agent is about to create. An agent's create is
//! refused until it acknowledges every candidate by id; the agent judges
//! whether the work is really the same. Also the "Similar:" hint after
//! quick add.
//!
//! The matching rule: the new task's title and notes are split into words;
//! stop words and words under 3 letters are dropped. A task is a candidate
//! when at least [`MIN_SHARED_TERMS`] of those words (each as a prefix,
//! after porter stemming) occur in its title, notes or out of scope, or when
//! it has the same ticket. Candidates are in the new task's project (any
//! project when it has none; same-ticket tasks from any project), open, in
//! progress, awaiting review or done within [`DONE_WINDOW`]. Same-ticket
//! tasks come first, then by bm25.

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
/// Words of a long note beyond this many are not searched.
const MAX_TERMS: usize = 64;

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

/// What [`Service::create_task_checked`] did.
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
        let owner = self.prepare_new(&mut input)?;
        let now = self.clock.now();
        self.store.tx(|tx| {
            let t = build_new_task(tx, actor, input, now, owner.as_deref())?;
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

/// The distinct search words of a task's title and notes, lowercased.
fn query_terms(title: &str, notes: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    format!("{title} {notes}")
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| {
            w.chars().count() >= 3
                && !STOP_WORDS_EN.contains(&w.as_str())
                && !STOP_WORDS_ES.contains(&w.as_str())
        })
        .filter(|w| seen.insert(w.clone()))
        .take(MAX_TERMS)
        .collect()
}

/// An FTS5 prefix query for one word (words are alphanumeric, so quoting
/// is enough).
fn prefix(term: &str) -> String {
    format!("\"{term}\"*")
}

/// Up to `limit` candidates for `t` (excluding `t` itself when it has an id).
fn candidates(
    tx: &Transaction,
    t: &Task,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<DuplicateCandidate>> {
    let terms = query_terms(&t.title, &t.notes);
    // How many distinct words each task shares with `t`.
    let mut shared: HashMap<i64, usize> = HashMap::new();
    {
        let mut stmt = tx.prepare("SELECT rowid FROM tasks_fts WHERE tasks_fts MATCH ?1")?;
        for term in &terms {
            let ids = stmt.query_map([prefix(term)], |r| r.get::<_, i64>(0))?;
            for id in ids {
                *shared.entry(id?).or_default() += 1;
            }
        }
    }
    shared.retain(|_, n| *n >= MIN_SHARED_TERMS);
    let mut score: HashMap<i64, f64> = HashMap::new();
    if !shared.is_empty() {
        let any = terms
            .iter()
            .map(|w| prefix(w))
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
    for id in score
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
            // bm25 is lower for better matches; a ticket-only match sorts last
            // among same-ticket tasks.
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
    use super::query_terms;

    #[test]
    fn terms_drop_stop_words_short_words_and_repeats() {
        assert_eq!(
            query_terms("Fix the CI cache in /login", "Para el cache del login"),
            vec!["fix", "cache", "login"]
        );
    }
}
