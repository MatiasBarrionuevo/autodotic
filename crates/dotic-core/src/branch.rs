//! Pure branch naming rules: tickets, owners, slugs, generated names and the
//! pattern check. No store and no git access.

use regex::Regex;
use std::sync::OnceLock;

const MAX_SLUG: usize = 50;

/// Trim and upper-case a ticket, requiring the `ABC-123` shape.
pub fn normalize_ticket(s: &str) -> Result<String, String> {
    let t = s.trim().to_uppercase();
    if ticket_re().is_match(&t) {
        Ok(t)
    } else {
        Err(format!(
            "ticket must look like PDS-123 (got {:?})",
            s.trim()
        ))
    }
}

fn ticket_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z][A-Z0-9]*-[0-9]+$").unwrap())
}

fn owner_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9._-]*$").unwrap())
}

/// Latin-script letters (Basic Latin through Latin Extended-B, plus Latin
/// Extended Additional) are transliterated; other scripts are not.
fn is_latin(c: char) -> bool {
    (c as u32) < 0x250 || ('\u{1E00}'..='\u{1EFF}').contains(&c)
}

/// Owner characters: `[a-z0-9][a-z0-9._-]*`, and nothing `git
/// check-ref-format` rejects in a path component: no `..`, no trailing `.`
/// or `.lock`.
pub fn valid_owner(s: &str) -> bool {
    owner_re().is_match(s) && !s.contains("..") && !s.ends_with('.') && !s.ends_with(".lock")
}

/// Slug with the ticket prefix stripped, before the length cut.
fn slug_uncut(title: &str, ticket: Option<&str>) -> String {
    let mut rest = title.trim();
    if let Some(t) = ticket {
        if !t.is_empty() && rest.len() >= t.len() && rest.is_char_boundary(t.len()) {
            let (head, tail) = rest.split_at(t.len());
            let sep_ok = tail.is_empty()
                || tail.starts_with([':', '-'])
                || tail.starts_with(char::is_whitespace);
            if head.eq_ignore_ascii_case(t) && sep_ok {
                rest = tail.trim_start_matches(|c: char| c == ':' || c == '-' || c.is_whitespace());
            }
        }
    }
    let mut out = String::new();
    // Only Latin-script letters and digits are transliterated; symbols, emoji
    // and other scripts (which deunicode would romanize) act as separators.
    let ascii: String = rest
        .chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_string()
            } else if c.is_alphanumeric() && is_latin(c) {
                deunicode::deunicode_char(c).unwrap_or(" ").to_string()
            } else {
                " ".to_string()
            }
        })
        .collect();
    for c in ascii.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Lowercase ASCII slug of at most 50 characters; may be empty.
pub fn slug(title: &str, ticket: Option<&str>) -> String {
    let full = slug_uncut(title, ticket);
    if full.len() <= MAX_SLUG {
        return full;
    }
    // The slug is pure ASCII, so byte indexes are char indexes.
    if full.as_bytes()[MAX_SLUG] == b'-' {
        return full[..MAX_SLUG].trim_end_matches('-').to_string();
    }
    match full[..MAX_SLUG].rfind('-') {
        Some(i) => full[..i].trim_end_matches('-').to_string(),
        None => full[..MAX_SLUG].to_string(),
    }
}

/// `<owner>/<ticket>_<slug>` (the ticket lowercased, e.g. `pds-1`) or
/// `<owner>/<slug>`; empty slug becomes `task-<id>`.
pub fn generate(owner: &str, ticket: Option<&str>, title: &str, id: i64) -> String {
    let mut s = slug(title, ticket);
    if s.is_empty() {
        s = format!("task-{id}");
    }
    match ticket {
        Some(t) => format!("{owner}/{}_{s}", t.to_ascii_lowercase()),
        None => format!("{owner}/{s}"),
    }
}

/// Check `^<owner>/(<ticket>_)?[a-z0-9]+(-[a-z0-9]+)*$`, the ticket prefix
/// all upper- or all lower-case (`PDS-1_` or `pds-1_`, never `Pds-1_`). With
/// a task ticket the optional prefix must be that ticket.
pub fn check_pattern(name: &str, owner: &str, ticket: Option<&str>) -> Result<(), String> {
    let prefix = match ticket {
        Some(t) => format!(
            "(?:{}|{})",
            regex::escape(&t.to_ascii_uppercase()),
            regex::escape(&t.to_ascii_lowercase())
        ),
        None => "(?:[A-Z][A-Z0-9]*|[a-z][a-z0-9]*)-[0-9]+".to_string(),
    };
    let re = Regex::new(&format!(
        "^{}/({}_)?[a-z0-9]+(-[a-z0-9]+)*$",
        regex::escape(owner),
        prefix
    ))
    .map_err(|e| e.to_string())?;
    if re.is_match(name) {
        return Ok(());
    }
    let with = match ticket {
        Some(t) => format!(
            "{owner}/{}_fix-login-error or {owner}/fix-login-error",
            t.to_ascii_lowercase()
        ),
        None => format!("{owner}/pds-1_fix-login-error or {owner}/fix-login-error"),
    };
    Err(format!("branch must look like {with}"))
}

/// Disambiguate a colliding generated name.
pub fn with_suffix(name: &str, id: i64) -> String {
    format!("{name}-{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_normalizes() {
        assert_eq!(normalize_ticket(" pds-1 ").unwrap(), "PDS-1");
        assert_eq!(normalize_ticket("ABC-1234").unwrap(), "ABC-1234");
        for bad in ["PDS1", "1-PDS", "PDS-", "PDS_1", ""] {
            assert!(normalize_ticket(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn owner_validation() {
        assert!(valid_owner("mbarrionuevo"));
        assert!(valid_owner("m.b-x_1"));
        assert!(valid_owner("m.lockx"));
        // What `git check-ref-format` rejects in a path component.
        for bad in [
            "", "-x", "M", "a/b", "mb..x", "mb.lock", "mb.", "a.b..", "x.lock",
        ] {
            assert!(!valid_owner(bad), "{bad}");
        }
    }

    #[test]
    fn slug_strips_ticket_any_case() {
        assert_eq!(slug("pds-1: Fix login", Some("PDS-1")), "fix-login");
        assert_eq!(slug("PDS-1", Some("PDS-1")), "");
        assert_eq!(slug("pds-1-fix", Some("PDS-1")), "fix");
    }

    #[test]
    fn slug_keeps_other_ticket() {
        assert_eq!(slug("PDS-2 fix", Some("PDS-1")), "pds-2-fix");
        assert_eq!(slug("PDS-12 fix", Some("PDS-1")), "pds-12-fix");
    }

    #[test]
    fn slug_transliterates() {
        assert_eq!(slug("Corrección de Ñandú", None), "correccion-de-nandu");
    }

    #[test]
    fn slug_cuts_at_hyphen_without_trailing_dash() {
        let title = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        assert_eq!(title.len(), 56);
        let long = format!("{title} lambda mu nu");
        let full = slug_uncut(&long, None);
        let cut = slug(&long, None);
        assert!(cut.len() <= 50);
        assert!(cut.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()));
        assert!(full.starts_with(&cut));
        assert!(full.as_bytes()[cut.len()] == b'-');
        let word = "a".repeat(70);
        assert_eq!(slug(&word, None), "a".repeat(50));
    }

    #[test]
    fn slug_cut_exactly_before_hyphen() {
        let t = format!("{} tail", "a".repeat(50));
        assert_eq!(slug(&t, None), "a".repeat(50));
    }

    #[test]
    fn generate_forms() {
        assert_eq!(
            generate("mbarrionuevo", Some("PDS-1"), "Fix login error", 3),
            "mbarrionuevo/pds-1_fix-login-error"
        );
        assert_eq!(
            generate("mbarrionuevo", None, "Fix login error", 3),
            "mbarrionuevo/fix-login-error"
        );
        assert_eq!(
            generate("mbarrionuevo", None, "🔥", 7),
            "mbarrionuevo/task-7"
        );
        assert_eq!(generate("o", None, "修复登录", 5), "o/task-5");
        assert_eq!(slug("修复 login", None), "login");
        assert_eq!(generate("o", Some("PDS-1"), "🔥", 7), "o/pds-1_task-7");
    }

    #[test]
    fn pattern_check() {
        let t = Some("PDS-1");
        assert!(check_pattern("mbarrionuevo/PDS-1_fix-x", "mbarrionuevo", t).is_ok());
        assert!(check_pattern("mbarrionuevo/fix-x", "mbarrionuevo", t).is_ok());
        assert!(check_pattern("mbarrionuevo/PDS-2_fix-x", "mbarrionuevo", t).is_err());
        assert!(check_pattern("mbarrionuevo/pds-1_fix-x", "mbarrionuevo", t).is_ok());
        assert!(check_pattern("mbarrionuevo/Pds-1_fix-x", "mbarrionuevo", t).is_err());
        assert!(check_pattern("mbarrionuevo/pds-2_fix-x", "mbarrionuevo", t).is_err());
        for bad in [
            "other/fix-x",
            "mbarrionuevo/Fix",
            "mbarrionuevo/fix--x",
            "mbarrionuevo/_fix",
            "mbarrionuevo/fix-",
        ] {
            assert!(check_pattern(bad, "mbarrionuevo", t).is_err(), "{bad}");
        }
        let e = check_pattern("x", "mbarrionuevo", Some("PDS-1")).unwrap_err();
        assert!(e.contains("mbarrionuevo/pds-1_fix-login-error or mbarrionuevo/fix-login-error"));
        assert!(check_pattern("o/PDS-9_fix", "o", None).is_ok());
        assert!(check_pattern("o/pds-9_fix", "o", None).is_ok());
        assert!(check_pattern("o/Pds-9_fix", "o", None).is_err());
        let e = check_pattern("x", "o", None).unwrap_err();
        assert!(e.contains("o/pds-1_fix-login-error"), "{e}");
    }

    #[test]
    fn suffix() {
        assert_eq!(with_suffix("o/fix-x", 9), "o/fix-x-9");
    }
}
