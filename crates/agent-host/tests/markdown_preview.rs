//! Parity of `channels::markdown` with `markdownPreviewText` (`packages/contracts/src/markdown-preview-text.ts`):
//! `tests/fixtures/markdown-preview.json`, recorded by `tools/record-markdown-preview.ts` from the real `marked`
//! 18.1.1 lexer (token trees) and `markdownPreviewText` (previews) over hand-written and generated inputs.
use codebot_agent_host::channels::markdown::{lex, preview_text, skeleton};
use serde_json::{Value, json};

#[test]
fn the_markdown_preview_matches_marked() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/markdown-preview.json")).unwrap();
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let run = std::panic::catch_unwind(|| (lex(input).iter().map(skeleton).collect::<Vec<Value>>(), preview_text(input)));
        let Ok((tokens, preview)) = run else {
            failures.push(format!("{input:?}\n  panicked"));
            continue;
        };
        if json!(tokens) != case["tokens"] || json!(preview) != case["preview"] {
            failures.push(format!("{input:?}\n  want {}\n  got  {}\n  want preview {}\n  got  preview {preview:?}", case["tokens"], json!(tokens), case["preview"]));
        }
    }
    let shown: Vec<String> = failures.iter().take(8).cloned().collect();
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), fixture["cases"].as_array().unwrap().len(), shown.join("\n"));
}
