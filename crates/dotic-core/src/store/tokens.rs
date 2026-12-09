//! Persistence for agent tokens. Only the SHA-256 hex of a token is stored.
use super::Store;
use crate::error::{Error, Result};
use crate::tokens::AgentToken;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row};

fn parse_ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| Error::Invalid(format!("bad timestamp {s:?}: {e}")))
}

const COLS: &str = "id, name, created_at, last_used_at, revoked";

fn row_to_token(r: &Row) -> rusqlite::Result<(i64, String, String, Option<String>, bool)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
}

fn build(raw: (i64, String, String, Option<String>, bool)) -> Result<AgentToken> {
    Ok(AgentToken {
        id: raw.0,
        name: raw.1,
        created_at: parse_ts(&raw.2)?,
        last_used_at: raw.3.as_deref().map(parse_ts).transpose()?,
        revoked: raw.4,
    })
}

/// Inserts a token row inside the caller's transaction; names are unique.
pub(crate) fn insert_token_tx(
    tx: &rusqlite::Transaction,
    name: &str,
    hash: &str,
    now: DateTime<Utc>,
    launch_run_id: Option<i64>,
    workspace_id: Option<i64>,
) -> Result<AgentToken> {
    let dup: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_tokens WHERE name = ?1)",
        [name],
        |r| r.get(0),
    )?;
    if dup {
        return Err(Error::Invalid(format!(
            "token name {name:?} already exists"
        )));
    }
    tx.execute(
        "INSERT INTO agent_tokens (name, token_hash, created_at, launch_run_id, workspace_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, hash, now.to_rfc3339(), launch_run_id, workspace_id],
    )?;
    Ok(AgentToken {
        id: tx.last_insert_rowid(),
        name: name.to_string(),
        created_at: now,
        last_used_at: None,
        revoked: false,
    })
}

/// Deletes the token minted for a launch run.
pub(crate) fn delete_run_tokens_tx(tx: &rusqlite::Transaction, run_id: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM agent_tokens WHERE launch_run_id = ?1",
        [run_id],
    )?;
    Ok(())
}

/// Deletes the Continue tokens of a workspace.
pub(crate) fn delete_workspace_tokens_tx(tx: &rusqlite::Transaction, ws_id: i64) -> Result<()> {
    tx.execute("DELETE FROM agent_tokens WHERE workspace_id = ?1", [ws_id])?;
    Ok(())
}

/// Deletes the Continue tokens whose workspace is gone (removed, or its row
/// or task deleted) or whose task is closed; returns the workspace ids they
/// belonged to.
pub(crate) fn delete_orphan_continue_tokens_tx(tx: &rusqlite::Transaction) -> Result<Vec<i64>> {
    const ORPHAN: &str = "workspace_id IS NOT NULL AND workspace_id NOT IN ( \
         SELECT w.id FROM task_workspaces w JOIN tasks t ON t.id = w.task_id \
         WHERE w.removed_at IS NULL AND t.status NOT IN ('done','cancelled'))";
    let ids = tx
        .prepare(&format!(
            "SELECT DISTINCT workspace_id FROM agent_tokens WHERE {ORPHAN}"
        ))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    tx.execute(&format!("DELETE FROM agent_tokens WHERE {ORPHAN}"), [])?;
    Ok(ids)
}

impl Store {
    /// Look up by hash; if the token exists and is not revoked, stamp `last_used_at` and return its name.
    pub(crate) fn touch_token_by_hash(
        &self,
        hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<String>> {
        self.tx(|tx| {
            let found: Option<(i64, String)> = tx
                .query_row(
                    "SELECT id, name FROM agent_tokens WHERE token_hash = ?1 AND revoked = 0",
                    [hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match found {
                None => Ok(None),
                Some((id, name)) => {
                    tx.execute(
                        "UPDATE agent_tokens SET last_used_at = ?1 WHERE id = ?2",
                        params![now.to_rfc3339(), id],
                    )?;
                    Ok(Some(name))
                }
            }
        })
    }

    pub(crate) fn set_token_revoked(&self, id: i64) -> Result<()> {
        self.tx(|tx| {
            let n = tx.execute("UPDATE agent_tokens SET revoked = 1 WHERE id = ?1", [id])?;
            if n == 0 {
                return Err(Error::NotFound);
            }
            Ok(())
        })
    }

    /// Deletes a token row, but only once it has been revoked.
    pub(crate) fn delete_revoked_token(&self, id: i64) -> Result<()> {
        self.tx(|tx| {
            let revoked: Option<bool> = tx
                .query_row(
                    "SELECT revoked FROM agent_tokens WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            match revoked {
                None => Err(Error::NotFound),
                Some(false) => Err(Error::Invalid("revoke the token before deleting it".into())),
                Some(true) => {
                    tx.execute("DELETE FROM agent_tokens WHERE id = ?1", [id])?;
                    Ok(())
                }
            }
        })
    }

    pub(crate) fn all_tokens(&self) -> Result<Vec<AgentToken>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM agent_tokens \
             WHERE launch_run_id IS NULL AND workspace_id IS NULL ORDER BY created_at, id"
        ))?;
        let raws = stmt
            .query_map([], row_to_token)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raws.into_iter().map(build).collect()
    }

    /// Test helper: every column of every row of `table`, rendered as text.
    #[cfg(feature = "testing")]
    pub fn dump_table_text(&self, table: &str) -> Result<Vec<String>> {
        let conn = self.lock();
        let ncols = conn
            .prepare(&format!("SELECT * FROM {table}"))?
            .column_count();
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            for i in 0..ncols {
                let v: rusqlite::types::Value = r.get(i)?;
                out.push(format!("{v:?}"));
            }
        }
        Ok(out)
    }
}
