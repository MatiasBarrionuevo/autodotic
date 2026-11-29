use regex::Regex;

use super::model::{CmpOp, Combinator, Condition, RunOutput};

/// Empty condition list evaluates to `true`.
pub fn evaluate(conds: &[Condition], comb: Combinator, out: &RunOutput) -> bool {
    if conds.is_empty() {
        return true;
    }
    let haystack = format!("{}{}", out.stdout, out.stderr);
    let mut results = conds.iter().map(|c| eval_one(c, out, &haystack));
    match comb {
        Combinator::All => results.all(|r| r),
        Combinator::Any => results.any(|r| r),
    }
}

fn eval_one(cond: &Condition, out: &RunOutput, haystack: &str) -> bool {
    match cond {
        // A run that timed out or failed to start has no meaningful exit
        // code; it counts as "not equal" to every value.
        Condition::ExitCode { op, value } => match out.exit_code {
            Some(code) if !out.timed_out => op.apply(code, *value),
            _ => *op == CmpOp::Ne,
        },
        Condition::Contains { text } => haystack.contains(text.as_str()),
        Condition::Regex { pattern } => Regex::new(pattern).is_ok_and(|re| re.is_match(haystack)),
        Condition::Number { pattern, op, value } => Regex::new(pattern)
            .ok()
            .and_then(|re| {
                re.captures(haystack)
                    .and_then(|c| c.get(1))
                    .and_then(|m| m.as_str().trim().parse::<f64>().ok())
                    .filter(|n| n.is_finite())
            })
            .is_some_and(|n| op.apply(n, *value)),
    }
}
