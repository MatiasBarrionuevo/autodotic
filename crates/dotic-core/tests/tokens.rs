use chrono::{Duration, TimeZone, Utc};
use dotic_core::tokens::*;
use dotic_core::*;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap()
}

#[test]
fn created_token_verifies_to_its_name() {
    let s = Store::open_in_memory().unwrap();
    let (tok, plain) = create_token(&s, "claude-code", t0()).unwrap();
    assert!(plain.starts_with("adt_"));
    assert_eq!(tok.name, "claude-code");
    assert!(!tok.revoked);
    assert!(tok.last_used_at.is_none());
    let later = t0() + Duration::minutes(5);
    assert_eq!(
        verify_token(&s, &plain, later).unwrap(),
        Some("claude-code".to_string())
    );
    let listed = list_tokens(&s).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].last_used_at, Some(later));
}

#[test]
fn revoked_token_fails() {
    let s = Store::open_in_memory().unwrap();
    let (tok, plain) = create_token(&s, "a", t0()).unwrap();
    revoke_token(&s, tok.id).unwrap();
    assert_eq!(verify_token(&s, &plain, t0()).unwrap(), None);
    assert!(list_tokens(&s).unwrap()[0].revoked);
    assert!(matches!(revoke_token(&s, 9999), Err(Error::NotFound)));
}

#[test]
fn unknown_token_fails() {
    let s = Store::open_in_memory().unwrap();
    create_token(&s, "a", t0()).unwrap();
    assert_eq!(verify_token(&s, "adt_nope", t0()).unwrap(), None);
    assert_eq!(verify_token(&s, "", t0()).unwrap(), None);
}

#[test]
fn plaintext_is_not_stored() {
    let s = Store::open_in_memory().unwrap();
    let (_, plain) = create_token(&s, "a", t0()).unwrap();
    let rows = s.dump_table_text("agent_tokens").unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|v| !v.contains(&plain)));
}

#[test]
fn duplicate_or_invalid_name_rejected() {
    let s = Store::open_in_memory().unwrap();
    create_token(&s, "a", t0()).unwrap();
    assert!(matches!(
        create_token(&s, "a", t0()),
        Err(Error::Invalid(_))
    ));
    for bad in [
        "Claude Code",
        "",
        "UPPER",
        "has_underscore",
        &"x".repeat(33),
    ] {
        assert!(
            matches!(create_token(&s, bad, t0()), Err(Error::Invalid(_))),
            "{bad}"
        );
    }
}

#[test]
fn token_name_human_is_reserved() {
    let s = Store::open_in_memory().unwrap();
    let r = create_token(&s, "human", t0());
    assert!(matches!(r, Err(Error::Invalid(m)) if m.contains("reserved")));
    assert!(list_tokens(&s).unwrap().is_empty());
    assert!(create_token(&s, "human-helper", t0()).is_ok());
}

#[test]
fn revoked_token_can_be_deleted_and_name_reused() {
    let s = Store::open_in_memory().unwrap();
    let (tok, _) = create_token(&s, "claude-code", t0()).unwrap();
    revoke_token(&s, tok.id).unwrap();
    delete_token(&s, tok.id).unwrap();
    assert!(list_tokens(&s).unwrap().is_empty());
    let (_, plain) = create_token(&s, "claude-code", t0()).unwrap();
    assert_eq!(
        verify_token(&s, &plain, t0()).unwrap().as_deref(),
        Some("claude-code")
    );
}

#[test]
fn active_token_cannot_be_deleted() {
    let s = Store::open_in_memory().unwrap();
    let (tok, plain) = create_token(&s, "cursor", t0()).unwrap();
    let r = delete_token(&s, tok.id);
    assert!(matches!(r, Err(Error::Invalid(m)) if m.contains("revoke")));
    assert!(verify_token(&s, &plain, t0()).unwrap().is_some());
}

#[test]
fn deleting_missing_token_is_not_found() {
    let s = Store::open_in_memory().unwrap();
    assert!(matches!(delete_token(&s, 42), Err(Error::NotFound)));
}
