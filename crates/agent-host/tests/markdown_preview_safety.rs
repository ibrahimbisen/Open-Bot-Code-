//! Crafted multi-byte inputs next to markdown syntax must never panic the lexer.
use codebot_agent_host::channels::markdown::{lex, preview_text};

#[test]
fn multibyte_next_to_syntax_does_not_panic() {
    let units = ["漢", "字", "😀", "é", "e\u{301}", "\u{200d}", "。", "ß", "İ"];
    let syntax = [
        "[", "](", "![", "](x)", "[a](b(c)d)", "[a](<b>)", "- ", "1. ", "* ", "> ", ">", "> - ", "- > ", "**", "__", "~~", "`", "$$",
        "\\[", "@[", "[a]: b\n", "[a][b]", "\n", "  ", "\t",
    ];
    let mut cases = 0;
    for u in units {
        for s in syntax {
            for t in syntax {
                for input in [
                    format!("{u}{s}{u}{t}{u}"),
                    format!("{s}{u}{t}{u}{s}"),
                    format!("{u}{s}{t}{u}\n{s}{u}{t}"),
                    format!("- {u}{s}\n{u}{t}\n- {t}{u}"),
                    format!("> {u}{s}\n{t}{u}\n> {u}"),
                    format!("[{u}]({u}{s}{u}) ![{u}]({u}{t}) {u}"),
                ] {
                    let run = std::panic::catch_unwind(|| {
                        let _ = lex(&input);
                        preview_text(&input)
                    });
                    assert!(run.is_ok(), "panic on {input:?}");
                    cases += 1;
                }
            }
        }
    }
    assert!(cases > 1000);
}
