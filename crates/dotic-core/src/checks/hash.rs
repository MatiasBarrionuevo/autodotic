use sha2::{Digest, Sha256};
use std::fmt::Write;

use super::model::CheckDef;

/// SHA-256 hex of the serde_json encoding of the whole definition. Field order
/// is fixed by the struct definitions, so the encoding is deterministic.
pub fn def_hash(def: &CheckDef) -> String {
    let bytes = serde_json::to_vec(def).expect("CheckDef serializes to JSON");
    Sha256::digest(&bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
