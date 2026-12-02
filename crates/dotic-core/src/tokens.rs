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
    store.tx(|tx| create_token_tx(tx, name, now, None, None))
}

/// Mints a token inside the caller's transaction. The name is not checked
/// against the `[a-z0-9-]` rule: launch tokens are named by the app
/// (`launch #<run> (<launcher>)`), never by a user. Reserved names are still
/// refused. `launch_run_id` / `workspace_id` mark app-owned tokens, which
/// `list_tokens` hides.
pub(crate) fn create_token_tx(
    tx: &Transaction,
    name: &str,
    now: DateTime<Utc>,
    launch_run_id: Option<i64>,
    workspace_id: Option<i64>,
) -> Result<(AgentToken, String)> {
    if RESERVED_NAMES.contains(&name) {
        return Err(Error::Invalid(format!("token name {name:?} is reserved")));
    }
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let plaintext = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    let token = insert_token_tx(
        tx,
        name,
        &hash(&plaintext),
        now,
        launch_run_id,
        workspace_id,
    )?;
    Ok((token, plaintext))
}

/// Deletes the token minted for a launch run.
pub(crate) fn delete_launch_tokens(tx: &Transaction, run_id: i64) -> Result<()> {
    crate::store::tokens::delete_run_tokens_tx(tx, run_id)
}

/// Deletes the Continue tokens of a workspace.
pub(crate) fn delete_workspace_tokens(tx: &Transaction, ws_id: i64) -> Result<()> {
    crate::store::tokens::delete_workspace_tokens_tx(tx, ws_id)
}

/// See `store::tokens::delete_orphan_continue_tokens_tx`.
pub(crate) fn delete_orphan_continue_tokens(tx: &Transaction) -> Result<Vec<i64>> {
    crate::store::tokens::delete_orphan_continue_tokens_tx(tx)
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

/// The tokens a user manages: the app's launch and Continue tokens are hidden.
pub fn list_tokens(store: &Store) -> Result<Vec<AgentToken>> {
    store.all_tokens()
}
