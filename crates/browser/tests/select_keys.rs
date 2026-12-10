//! `select` chooses options as TS `BrowserCdp.selectOption` does: focus and typeahead keys for a single-select (the page
//! sees the keys; a select the page replaces meanwhile is followed), clicks for a multi-select, a checked result and the
//! TS failure texts. Fixture `29-select.html` on the test Chrome (never the person's browser).
mod common;
use codebot_browser::{tab::DialogPolicy, tab::WaitUntil, target::Target};
use common::*;
use serde_json::json;
use std::time::Duration;

const T: Duration = Duration::from_secs(20);

fn css(selector: &str) -> Target {
    Target::Css { selector: selector.to_string(), nth: None }
}

fn values(list: &[&str]) -> Vec<String> {
    list.iter().map(|v| v.to_string()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn select_uses_keys_and_clicks_like_ts() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found (set CB_BROWSER_ROOT)");
        return;
    }
    let (b, _root) = launch("select-keys", DialogPolicy::Manual).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(&file_url("29-select"), WaitUntil::Load, T).await.unwrap();

    // Typeahead: "Blueberry" is the second option with initial B; each press moves along the B options.
    assert_eq!(tab.select_target(&css("#cycle"), &values(&["c"])).await.unwrap(), values(&["c"]));
    let log = tab.eval("window.__log.join(' ')").await.unwrap();
    assert_eq!(log, json!("key:B cycle:b key:B cycle:c"), "the page sees the keys and one change per move");
    // By label, and back to an earlier option.
    assert_eq!(tab.select_target(&css("#cycle"), &values(&["Apple"])).await.unwrap(), values(&["a"]));
    // Already selected: no key at all.
    tab.eval("window.__log = []").await.unwrap();
    assert_eq!(tab.select_target(&css("#cycle"), &values(&["a"])).await.unwrap(), values(&["a"]));
    assert_eq!(tab.eval("window.__log.length").await.unwrap(), json!(0));

    // TS failure texts.
    let fail = |r: codebot_browser::Res<Vec<String>>| r.unwrap_err().to_string();
    assert_eq!(fail(tab.select_target(&css("#cycle"), &values(&["d"])).await), "A requested option is disabled.");
    assert_eq!(fail(tab.select_target(&css("#cycle"), &values(&["nope"])).await), "One or more requested options do not exist.");
    assert_eq!(
        fail(tab.select_target(&css("#cycle"), &values(&["a", "b"])).await),
        "A single-select accepts only one requested value."
    );
    assert_eq!(
        fail(tab.select_target(&css("#dup"), &values(&["Same"])).await),
        "A requested option is ambiguous. Use a unique option value."
    );
    assert_eq!(fail(tab.select_target(&css("body"), &values(&["a"])).await), "Target is not a select element.");

    // A select the page replaces after its first change: the replacement under the same point gets the next keys.
    assert_eq!(tab.select_target(&css("#swap"), &values(&["3"])).await.unwrap(), values(&["3"]));
    assert_eq!(tab.eval("document.getElementById('swapped')?.value ?? null").await.unwrap(), json!("3"));
    assert_eq!(tab.eval("window.__log.filter(e => e.startsWith('swap:')).join(' ')").await.unwrap(), json!("swap:3"));

    // The page gets the focus events of a focus (as in TS: focus emulation, the tab's page counts as focused).
    assert_eq!(tab.select_target(&css("#focus"), &values(&["2"])).await.unwrap(), values(&["2"]));
    assert_eq!(tab.eval("window.__log.includes('focused')").await.unwrap(), json!(true));

    // Multi-select: a click on each option, the next ones with the platform's additive modifier.
    assert_eq!(tab.select_target(&css("#multi"), &values(&["b", "Red"])).await.unwrap(), values(&["r", "b"]));
    let log = tab.eval("window.__log.filter(e => e.startsWith('multi:')).join(' ')").await.unwrap();
    assert_eq!(log, json!("multi:r multi:r,b"));

    // An option with no label: Home and arrow keys; a closed select on macOS ignores arrows (TS text).
    let blank = tab.select_target(&css("#blank"), &values(&[""])).await;
    if cfg!(target_os = "macos") {
        if let Err(e) = &blank {
            assert!(e.to_string().ends_with("which macOS does not."), "{e}");
        }
    } else {
        assert_eq!(blank.unwrap(), values(&[""]));
    }
    b.close().await;
}

#[test]
fn keyboard_plan_matches_ts() {
    use codebot_browser::input::{SelectKeys, select_keys};
    assert_eq!(select_keys(2, 2, &[0, 1, 2], &[2], "Cherry").unwrap(), SelectKeys::None);
    assert_eq!(select_keys(2, 0, &[0, 1, 2], &[1, 2], "Blueberry").unwrap(), SelectKeys::Typeahead { initial: 'B', presses: 2 });
    assert_eq!(select_keys(2, 0, &[0, 2], &[], "").unwrap(), SelectKeys::Arrows(1));
    assert_eq!(
        select_keys(2, 0, &[0, 1, 2], &[1], "B").unwrap_err().to_string(),
        "Select target returned an invalid typeahead navigation plan."
    );
}
