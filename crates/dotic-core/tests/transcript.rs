use dotic_core::transcript::{find_transcript, parse_transcript, TranscriptEntry};
use serde_json::json;

const ID: &str = "11111111-2222-3333-4444-555555555555";

fn fixture() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/transcript.jsonl"
    ))
    .unwrap()
}

#[test]
fn parses_text_tool_calls_and_results() {
    let e = parse_transcript(&fixture());
    assert_eq!(
        e,
        vec![
            TranscriptEntry::User {
                text: "List the files please".into()
            },
            TranscriptEntry::Assistant {
                text: "Sure, running ls.".into()
            },
            TranscriptEntry::ToolCall {
                name: "Bash".into(),
                summary: "ls".into(),
                input: json!({"description":"list","command":"ls"}),
            },
            TranscriptEntry::ToolResult {
                text: "a.txt\nb.txt".into(),
                is_error: false
            },
            TranscriptEntry::ToolCall {
                name: "Read".into(),
                summary: "/w/missing.txt".into(),
                input: json!({"limit":5,"file_path":"/w/missing.txt"}),
            },
            TranscriptEntry::ToolResult {
                text: "No such file".into(),
                is_error: true
            },
            TranscriptEntry::Assistant {
                text: "Two files: a.txt and b.txt.".into()
            },
            TranscriptEntry::User {
                text: "Thanks".into()
            },
        ]
    );
}

#[test]
fn summary_truncates_on_char_boundary() {
    let long = "é".repeat(200);
    let line = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"X","input":{"foo":long}}]}});
    let e = parse_transcript(&line.to_string());
    match &e[0] {
        TranscriptEntry::ToolCall { summary, .. } => {
            assert_eq!(summary.chars().count(), 121);
            assert!(summary.ends_with('…'));
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn parse_skips_malformed_and_partial_lines() {
    let text = format!(
        "garbage\n\n{}\n{{\"type\":\"user\",\"message\":{{\"content\":\"cut off",
        r#"{"type":"user","message":{"role":"user","content":"hi"}}"#
    );
    assert_eq!(
        parse_transcript(&text),
        vec![TranscriptEntry::User { text: "hi".into() }]
    );
}

#[test]
fn find_rejects_non_uuid() {
    let d = std::env::temp_dir().join(format!("dotic-tr-rej-{}", std::process::id()));
    std::fs::create_dir_all(d.join("projects/p")).unwrap();
    std::fs::write(d.join("x.jsonl"), "").unwrap();
    assert_eq!(find_transcript(&d, "../x"), None);
    assert_eq!(find_transcript(&d, "*"), None);
    assert_eq!(find_transcript(&d, &ID.to_uppercase()), None);
}

#[test]
fn find_locates_in_any_project_folder() {
    let d = std::env::temp_dir().join(format!("dotic-tr-find-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(find_transcript(&d, ID), None); // missing projects dir
    std::fs::create_dir_all(d.join("projects/-home-a")).unwrap();
    std::fs::create_dir_all(d.join("projects/-home-b")).unwrap();
    let f = d.join("projects/-home-b").join(format!("{ID}.jsonl"));
    std::fs::write(&f, "").unwrap();
    assert_eq!(find_transcript(&d, ID), Some(f));
}
