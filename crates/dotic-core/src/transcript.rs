//! Read-only parser for Claude Code session transcripts (JSONL).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

const SUMMARY_MAX: usize = 120;
const PREFERRED_KEYS: [&str; 6] = [
    "command",
    "file_path",
    "pattern",
    "path",
    "url",
    "description",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptEntry {
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        name: String,
        summary: String,
        input: Value,
    },
    ToolResult {
        text: String,
        is_error: bool,
    },
}

fn is_session_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    const LENS: [usize; 5] = [8, 4, 4, 4, 12];
    parts.len() == 5
        && parts.iter().zip(LENS).all(|(p, n)| {
            p.len() == n
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Locate `<claude_home>/projects/<any dir>/<session_id>.jsonl` (one level deep).
pub fn find_transcript(claude_home: &Path, session_id: &str) -> Option<PathBuf> {
    if !is_session_id(session_id) {
        return None;
    }
    let file = format!("{session_id}.jsonl");
    for entry in std::fs::read_dir(claude_home.join("projects"))
        .ok()?
        .flatten()
    {
        let candidate = entry.path().join(&file);
        if entry.path().is_dir() && candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn truncate(s: &str) -> String {
    match s.char_indices().nth(SUMMARY_MAX) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn summarize(input: &Value) -> String {
    let Some(obj) = input.as_object() else {
        return String::new();
    };
    let preferred = PREFERRED_KEYS
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str));
    let found = preferred.or_else(|| obj.values().find_map(Value::as_str));
    found.map(truncate).unwrap_or_default()
}

fn result_text(content: Option<&Value>) -> String {
    match content {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect(),
        Some(other) => other.to_string(),
    }
}

pub fn parse_transcript(text: &str) -> Vec<TranscriptEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let is_user = match v.get("type").and_then(Value::as_str) {
            Some("user") => true,
            Some("assistant") => false,
            _ => continue,
        };
        let text_entry = |t: &str| {
            if is_user {
                TranscriptEntry::User {
                    text: t.to_string(),
                }
            } else {
                TranscriptEntry::Assistant {
                    text: t.to_string(),
                }
            }
        };
        match v.pointer("/message/content") {
            Some(Value::String(s)) => out.push(text_entry(s)),
            Some(Value::Array(items)) => {
                for item in items {
                    match item.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = item.get("text").and_then(Value::as_str) {
                                out.push(text_entry(t));
                            }
                        }
                        Some("tool_use") => {
                            let input = item.get("input").cloned().unwrap_or(Value::Null);
                            out.push(TranscriptEntry::ToolCall {
                                name: item
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .into(),
                                summary: summarize(&input),
                                input,
                            });
                        }
                        Some("tool_result") => out.push(TranscriptEntry::ToolResult {
                            text: result_text(item.get("content")),
                            is_error: item
                                .get("is_error")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        }),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}
