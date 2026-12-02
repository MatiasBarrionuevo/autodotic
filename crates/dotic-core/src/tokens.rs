//! Agent tokens: bearer credentials for the local MCP server. The token's name
//! is how the agent appears in task history. Plaintext is returned once at
//! creation; only its SHA-256 hex is persisted.
use crate::error::{Error, Result};
use crate::store::tokens::insert_token_tx;
use crate::store::Store;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::Transaction;
use sha2::{Digest, Sha256};

const PREFIX: &str = "adt_";

/// Names that would be confused with the human in task history.
const RESERVED_NAMES: &[&str] = &["human"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToken {
    pub id: i64,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

fn hash(plaintext: &str) -> String {
    Sha256::digest(plaintext.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Create a token; returns the record and the plaintext (shown only this once).
pub fn create_token(store: &Store, name: &str, now: DateTime<Utc>) -> Result<(AgentToken, String)> {
    if !valid_name(name) {
        return Err(Error::Invalid(
            "token name must match [a-z0-9-]{1,32}".into(),
        ));
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(Error::Invalid(format!("token name {name:?} is reserved")));
    }
    store.tx(|tx| create_token_tx(tx, name, now, None))
}

/// Mints a token inside the caller's transaction. The name is not checked
/// against the `[a-z0-9-]` rule: launch tokens are named by the app
/// (`launch #<run> (<launcher>)`), never by a user.
pub fn create_token_tx(
    tx: &Transaction,
    name: &str,
    now: DateTime<Utc>,
    launch_run_id: Option<i64>,
) -> Result<(AgentToken, String)> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let plaintext = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    let token = insert_token_tx(tx, name, &hash(&plaintext), now, launch_run_id)?;
    Ok((token, plaintext))
}

/// Returns the agent name if the token is known and not revoked, and records use.
/// Unknown, revoked, or malformed input yields `Ok(None)`.
pub fn verify_token(store: &Store, plaintext: &str, now: DateTime<Utc>) -> Result<Option<String>> {
    if !plaintext.starts_with(PREFIX) {
        return Ok(None);
    }
    store.touch_token_by_hash(&hash(plaintext), now)
}

pub fn revoke_token(store: &Store, id: i64) -> Result<()> {
    store.set_token_revoked(id)
}

/// Removes a revoked token for good, freeing its name. History entries keep the
/// agent's name as text, so they are unaffected.
pub fn delete_token(store: &Store, id: i64) -> Result<()> {
    store.delete_revoked_token(id)
}

pub fn list_tokens(store: &Store) -> Result<Vec<AgentToken>> {
    store.all_tokens()
}
