//! What `velm_read_board` reports: each item's kind, place, words and look, each connector's ends, and the content of
//! the structured widgets, in the same field names the other tools take.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use vellum_doc::{Board, ConnectorEnd, Item, ItemId, ItemKind};

use crate::geometry::{self, Rect};
use crate::items::arrow_name;
use crate::look;
use crate::markdown;
use crate::shapes;
use crate::widgets::{chart, kanban, mindmap, table};

/// Every type name a read can report.
pub const TYPES: &[&str] = &[
    "sticky",
    "text",
    "shape",
    "frame",
    "connector",
    "table",
    "chart",
    "kanban",
    "mindmap",
    "image",
    "link",
    "embed",
    "ink",
    "group",
    "document",
    "agent",
    "agent_note",
    "file_tree",
    "browser",
];

/// In a listing, text longer than this is cut (reading the item by id gives all of it).
const LISTING_TEXT: usize = 2000;
const LISTING_ROWS: usize = 30;
const LISTING_CARDS: usize = 40;
const LISTING_NODES: usize = 200;

fn cut(text: String, full: bool, out: &mut Map<String, Value>, key: &str) {
    if !full && text.chars().count() > LISTING_TEXT {
        let short: String = text.chars().take(LISTING_TEXT).collect();
        out.insert(key.into(), json!(format!("{short}…")));
        out.insert(format!("{key}_cut"), json!(true));
    } else {
        out.insert(key.into(), json!(text));
    }
}

fn end(board: &Board, own: &vellum_doc::Placement, end: &ConnectorEnd) -> Value {
    match end.target {
        Some(id) if board.contains(id) => json!({ "item": id.to_string(), "anchor": geometry::anchor_name(end.anchor) }),
        // Bound to an item that is gone: drawn where it was (`connector.rs`), so report that point.
        _ => {
            let (x, y) = geometry::anchor_point(own, end.anchor);
            let mut out = json!({ "x": geometry::round(x), "y": geometry::round(y) });
            if let Some(id) = end.target {
                out["was_bound_to"] = json!(id.to_string());
            }
            out
        }
    }
}

/// One item as a reader sees it. `full`: nothing is shortened.
pub fn item(board: &Board, item: &Item, full: bool) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(item.id.to_string()));
    out.insert("type".into(), json!(look::type_name(&item.kind)));
    if let Some(parent) = item.parent
        && let Ok(holder) = board.item(parent)
    {
        let key = if matches!(holder.kind, ItemKind::Frame { .. }) { "frame" } else { "group" };
        out.insert(key.into(), json!(parent.to_string()));
    }
    match &item.kind {
        ItemKind::Connector { start, end: finish, routing, dash, thickness, captions, .. } => {
            out.insert("from".into(), end(board, &item.placement, start));
            out.insert("to".into(), end(board, &item.placement, finish));
            out.insert("start_arrow".into(), json!(arrow_name(start.arrowhead)));
            out.insert("end_arrow".into(), json!(arrow_name(finish.arrowhead)));
            out.insert("routing".into(), json!(routing.tag()));
            out.insert("dash".into(), json!(dash.tag()));
            out.insert("thickness".into(), json!(thickness));
            if !captions.is_empty() {
                out.insert(
                    "labels".into(),
                    captions
                        .iter()
                        .map(|c| json!({ "text": markdown::to_markdown(&c.text), "position": c.position }))
                        .collect::<Vec<_>>()
                        .into(),
                );
            }
        }
        ItemKind::Group => {
            if let Some(rect) = geometry::bounds(board, Some(&board.descendants(item.id))) {
                place(&mut out, rect, 0.0);
            }
            out.insert("items".into(), board.children(Some(item.id)).iter().map(|c| json!(c.to_string())).collect::<Vec<_>>().into());
        }
        _ => {
            let (w, h) = item.placement.scaled_size();
            place(&mut out, Rect::from_center(item.placement.x, item.placement.y, w, h), item.placement.rotation);
        }
    }
    match &item.kind {
        ItemKind::Sticky { text, .. } | ItemKind::Text { text } => cut(markdown::to_markdown(text), full, &mut out, "text"),
        ItemKind::Shape { form, text } => {
            out.insert("shape".into(), json!(shapes::name_of(&shapes::decode(form))));
            if !text.to_plain().is_empty() {
                cut(markdown::to_markdown(text), full, &mut out, "text");
            }
        }
        ItemKind::Frame { title, order, .. } => {
            out.insert("title".into(), json!(title.to_plain()));
            if let Some(order) = order {
                out.insert("slide".into(), json!(order));
            }
            out.insert("items".into(), json!(board.descendants(item.id).len()));
        }
        ItemKind::Table { model } => match table::decode(model) {
            Some(t) => {
                let mut summary = table::summary(&t);
                let total = t.row_count();
                if !full && total > LISTING_ROWS {
                    if let Some(rows) = summary["rows"].as_array_mut() {
                        rows.truncate(LISTING_ROWS);
                    }
                    summary["rows_total"] = json!(total);
                }
                out.insert("table".into(), summary);
            }
            None => unreadable(&mut out),
        },
        ItemKind::Chart { spec } => match chart::decode(spec) {
            Some(c) => {
                out.insert("chart".into(), chart::summary(&c));
            }
            None => unreadable(&mut out),
        },
        ItemKind::Kanban { board: token } => match kanban::decode(token) {
            Some(k) => {
                let mut summary = kanban::summary(&k);
                if !full && let Some(columns) = summary["columns"].as_array_mut() {
                    for column in columns {
                        if let Some(cards) = column["cards"].as_array_mut()
                            && cards.len() > LISTING_CARDS
                        {
                            let total = cards.len();
                            cards.truncate(LISTING_CARDS);
                            column["cards_total"] = json!(total);
                        }
                    }
                }
                out.insert("kanban".into(), summary);
            }
            None => unreadable(&mut out),
        },
        ItemKind::MindMap { model } => match mindmap::decode(model) {
            Some(m) => {
                let mut summary = mindmap::summary(&m);
                if !full && m.map.node_count() > LISTING_NODES {
                    prune(&mut summary["root"], 0);
                    summary["cut"] = json!(true);
                }
                out.insert("mindmap".into(), summary);
            }
            None => unreadable(&mut out),
        },
        ItemKind::Image { asset_id, crop } => {
            out.insert("asset_id".into(), json!(asset_id));
            if let Some(crop) = crop {
                out.insert("crop".into(), json!({ "x": crop.x, "y": crop.y, "width": crop.width, "height": crop.height }));
            }
        }
        ItemKind::LinkPreview { title, url, description, provider, .. }
        | ItemKind::Embed { title, url, description, provider, .. } => {
            for (key, value) in [("url", url), ("title", title), ("description", description), ("provider", provider)] {
                if let Some(value) = value {
                    out.insert(key.into(), json!(value));
                }
            }
        }
        ItemKind::Ink { points, thickness, .. } => {
            out.insert("points".into(), json!(points.len()));
            out.insert("thickness".into(), json!(thickness));
        }
        ItemKind::Document { asset_id, page_count, current_page } => {
            out.insert("asset_id".into(), json!(asset_id));
            out.insert("pages".into(), json!(page_count));
            out.insert("page".into(), json!(current_page));
        }
        ItemKind::Agent { label: text, .. } | ItemKind::AgentNote { title: text, .. } => {
            out.insert("title".into(), json!(text.to_plain()));
        }
        ItemKind::Connector { .. } | ItemKind::Group | ItemKind::FileTree { .. } | ItemKind::Browser { .. } => {}
    }
    look::describe(&item.kind, &item.style, &mut out);
    Value::Object(out)
}

fn unreadable(out: &mut Map<String, Value>) {
    out.insert("unreadable".into(), json!("This widget's content is in a form this Velm version cannot read."));
}

/// Keeps two levels of a mind map's tree, counting what was left out.
fn prune(node: &mut Value, depth: usize) {
    let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) else { return };
    if depth >= 1 {
        let hidden = children.len();
        node.as_object_mut().map(|o| o.remove("children"));
        node["children_hidden"] = json!(hidden);
        return;
    }
    for child in children {
        prune(child, depth + 1);
    }
}

fn place(out: &mut Map<String, Value>, rect: Rect, rotation: f64) {
    let (x, y) = rect.center();
    out.insert("x".into(), json!(geometry::round(x)));
    out.insert("y".into(), json!(geometry::round(y)));
    out.insert("width".into(), json!(geometry::round(rect.width)));
    out.insert("height".into(), json!(geometry::round(rect.height)));
    if rotation != 0.0 {
        out.insert("rotation".into(), json!(geometry::round(rotation)));
    }
}

/// Every word an item holds, for `query`.
pub fn words(item: &Item) -> String {
    let mut out = String::new();
    let mut push = |text: &str| {
        out.push_str(text);
        out.push('\n');
    };
    match &item.kind {
        ItemKind::Sticky { text, .. } | ItemKind::Text { text } | ItemKind::Shape { text, .. } => push(&text.to_plain()),
        ItemKind::Frame { title, .. } => push(&title.to_plain()),
        ItemKind::Agent { label, .. } => push(&label.to_plain()),
        ItemKind::AgentNote { title, .. } => push(&title.to_plain()),
        ItemKind::Connector { captions, .. } => captions.iter().for_each(|c| push(&c.text.to_plain())),
        ItemKind::LinkPreview { title, url, description, .. } | ItemKind::Embed { title, url, description, .. } => {
            [title, url, description].into_iter().flatten().for_each(|t| push(t));
        }
        ItemKind::Table { model } => {
            if let Some(t) = table::decode(model) {
                push(&table::summary(&t)["rows"].to_string());
            }
        }
        ItemKind::Chart { spec } => {
            if let Some(c) = chart::decode(spec) {
                push(&chart::summary(&c).to_string());
            }
        }
        ItemKind::Kanban { board } => {
            if let Some(k) = kanban::decode(board) {
                push(&kanban::summary(&k).to_string());
            }
        }
        ItemKind::MindMap { model } => {
            if let Some(m) = mindmap::decode(model) {
                push(&mindmap::summary(&m)["root"].to_string());
            }
        }
        _ => {}
    }
    out
}

/// Which items a read lists.
#[derive(Debug, Default)]
pub struct Filter {
    pub ids: Option<Vec<ItemId>>,
    pub frame: Option<ItemId>,
    pub types: Option<Vec<&'static str>>,
    pub query: Option<String>,
}

/// The items a filter selects, in drawing order. Connectors come with an item they are bound to.
pub fn select(board: &Board, filter: &Filter) -> (Vec<Item>, Vec<String>) {
    let all = board.items().unwrap_or_default();
    if let Some(ids) = &filter.ids {
        let missing = ids.iter().filter(|id| !board.contains(**id)).map(ToString::to_string).collect();
        let wanted: HashSet<ItemId> = ids.iter().copied().collect();
        return (all.into_iter().filter(|i| wanted.contains(&i.id)).collect(), missing);
    }
    let inside: Option<HashSet<ItemId>> = filter.frame.map(|frame| board.descendants(frame).into_iter().collect());
    let query = filter.query.as_ref().map(|q| q.to_lowercase());
    let chosen: Vec<Item> = all
        .iter()
        .filter(|item| {
            if let Some(inside) = &inside {
                let bound_inside = match &item.kind {
                    ItemKind::Connector { start, end, .. } => {
                        [start.target, end.target].into_iter().flatten().any(|t| inside.contains(&t))
                    }
                    _ => false,
                };
                if !inside.contains(&item.id) && !bound_inside {
                    return false;
                }
            }
            if let Some(types) = &filter.types
                && !types.contains(&look::type_name(&item.kind))
            {
                return false;
            }
            if let Some(query) = &query
                && !words(item).to_lowercase().contains(query.as_str())
            {
                return false;
            }
            true
        })
        .cloned()
        .collect();
    (chosen, Vec::new())
}
