//! Edge-triggered alert policy for check results.

use super::NotifyMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertDecision {
    Notify,
    Recovered,
    Silent,
}

/// `OnMatch` notifies on the not-matching -> matching edge and once on
/// recovery; `Always` notifies on every run.
pub fn alert_decision(mode: NotifyMode, last_match: Option<bool>, matched: bool) -> AlertDecision {
    match mode {
        NotifyMode::Always => AlertDecision::Notify,
        NotifyMode::OnMatch if matched && last_match != Some(true) => AlertDecision::Notify,
        NotifyMode::OnMatch if !matched && last_match == Some(true) => AlertDecision::Recovered,
        NotifyMode::OnMatch => AlertDecision::Silent,
    }
}
