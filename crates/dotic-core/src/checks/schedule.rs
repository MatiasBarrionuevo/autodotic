use chrono::{DateTime, Duration, Local, Utc};
use croner::{parser::CronParser, Cron};
use regex::Regex;

use super::model::{CheckDef, CheckRole, Condition, NotifyMode, Schedule};
use crate::error::Error;

fn parse_cron(expr: &str) -> Result<Cron, Error> {
    CronParser::builder()
        .build()
        .parse(expr)
        .map_err(|e| Error::Invalid(format!("bad cron expression {expr:?}: {e}")))
}

/// Checks `def` on its own and for `role`. Rules that depend on the task
/// (a command-less hand-off needs a blocker) are the service's.
pub fn validate(def: &CheckDef, role: CheckRole) -> Result<(), Error> {
    match &def.schedule {
        None | Some(Schedule::Once { .. }) => {}
        Some(Schedule::Interval { every_secs }) => {
            if *every_secs < 60 {
                return Err(Error::Invalid(
                    "interval must be at least 60 seconds".into(),
                ));
            }
        }
        Some(Schedule::Cron { expr }) => {
            parse_cron(expr)?;
        }
    }
    for c in &def.conditions {
        if let Condition::Regex { pattern } | Condition::Number { pattern, .. } = c {
            Regex::new(pattern)
                .map_err(|e| Error::Invalid(format!("bad regex {pattern:?}: {e}")))?;
        }
        if let Condition::Number { value, .. } = c {
            if !value.is_finite() {
                return Err(Error::Invalid(
                    "number condition value must be finite".into(),
                ));
            }
        }
    }
    if !(1..=3600).contains(&def.timeout_secs) {
        return Err(Error::Invalid(
            "timeout_secs must be between 1 and 3600".into(),
        ));
    }
    match (def.notify_mode, role) {
        (NotifyMode::OnMatchComplete, CheckRole::Ready) => {
            return Err(Error::Invalid(
                "on_match_complete is only for a done check".into(),
            ));
        }
        (NotifyMode::OnMatchComplete, _) if def.command.is_none() => {
            return Err(Error::Invalid(
                "on_match_complete requires a command".into(),
            ));
        }
        (NotifyMode::OnMatchHandoff, CheckRole::Done) => {
            return Err(Error::Invalid(
                "on_match_handoff is only for a ready check".into(),
            ));
        }
        _ => {}
    }
    // A command-less hand-off waits for blockers, so its schedule is ignored.
    if def.command.is_none() && !def.hands_off_when_unblocked() && def.schedule.is_none() {
        return Err(Error::Invalid(
            "a check without a command needs a schedule".into(),
        ));
    }
    if def.notify_mode == NotifyMode::OnMatchHandoff {
        if def.handoff_launcher_id.is_none() {
            return Err(Error::Invalid(
                "on_match_handoff requires handoff_launcher_id".into(),
            ));
        }
    } else if def.handoff_launcher_id.is_some() {
        return Err(Error::Invalid(
            "handoff_launcher_id requires notify_mode on_match_handoff".into(),
        ));
    }
    Ok(())
}

/// Next run strictly after `after`; `None` when there is none.
pub fn next_run(schedule: &Schedule, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match schedule {
        Schedule::Once { at } => (*at > after).then_some(*at),
        Schedule::Interval { every_secs } => {
            let secs = i64::try_from(*every_secs).ok()?;
            after.checked_add_signed(Duration::try_seconds(secs)?)
        }
        Schedule::Cron { expr } => {
            let cron = parse_cron(expr).ok()?;
            let local = after.with_timezone(&Local);
            cron.find_next_occurrence(&local, false)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }
    }
}
