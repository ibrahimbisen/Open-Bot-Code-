//! Message splitting (`messaging-chunks.ts`). Lengths are UTF-16 code units, like `String.length`.
use crate::js::{js_trim, js_trim_start, utf16_len};

pub const FENCE: &str = "```";

/// Splits Markdown into parts of at most `limit` UTF-16 units. An open code fence is closed at the end of a
/// part and opened again at the start of the next one.
pub fn chunk_markdown(text: &str, limit: usize) -> Vec<String> {
    let reserve = FENCE.len() + 1;
    let piece_size = limit.saturating_sub(reserve * 2);
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_fence = false;
    for line in text.split('\n') {
        let pieces = if utf16_len(line) > piece_size {
            hard_split(line, piece_size)
        } else {
            vec![line.to_string()]
        };
        for piece in pieces {
            let next = if current.is_empty() {
                piece.clone()
            } else {
                format!("{current}\n{piece}")
            };
            if utf16_len(&next) + if in_fence { reserve } else { 0 } > limit {
                // flush
                if !js_trim(&current).is_empty() {
                    chunks.push(if in_fence {
                        format!("{current}\n{FENCE}")
                    } else {
                        current.clone()
                    });
                    current = if in_fence {
                        FENCE.to_string()
                    } else {
                        String::new()
                    };
                }
                current = if current.is_empty() {
                    piece
                } else {
                    format!("{current}\n{piece}")
                };
            } else {
                current = next;
            }
        }
        if js_trim_start(line).starts_with(FENCE) {
            in_fence = !in_fence;
        }
    }
    if !js_trim(&current).is_empty() && current != FENCE {
        chunks.push(current);
    }
    if chunks.is_empty() {
        vec![String::new()]
    } else {
        chunks
    }
}

fn hard_split(line: &str, size: usize) -> Vec<String> {
    let size = size.max(1);
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut units = 0usize;
    for c in line.chars() {
        let width = c.len_utf16();
        if units + width > size && !part.is_empty() {
            parts.push(std::mem::take(&mut part));
            units = 0;
        }
        part.push(c);
        units += width;
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(chunk_markdown("hello", 100), vec!["hello"]);
        assert_eq!(chunk_markdown("", 100), vec![""]);
    }

    #[test]
    fn fence_is_closed_and_reopened() {
        let text = format!("```rust\n{}\n```", "x\n".repeat(30));
        let chunks = chunk_markdown(&text, 40);
        assert!(chunks.len() > 1);
        assert!(chunks[0].ends_with("\n```"));
        assert!(chunks[1].starts_with("```"));
        assert!(chunks.iter().all(|c| utf16_len(c) <= 40));
    }

    #[test]
    fn long_line_is_cut_without_splitting_a_pair() {
        let text = "\u{1F600}".repeat(40);
        for chunk in chunk_markdown(&text, 20) {
            assert!(utf16_len(&chunk) <= 20);
        }
    }
}
