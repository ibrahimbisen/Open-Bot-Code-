//! The structured widgets. Each lives inside one item as an opaque JSON token of its model crate (`vellum-table`,
//! `vellum-chart`, `vellum-flow`, `vellum-mindmap`), encoded exactly as the app encodes it. A token is one value in the
//! CRDT, so an edit to a widget replaces the whole token (last writer wins if a person edits the same widget at the
//! same moment); every call pulls the board first, so the edit is based on the current token.

pub mod chart;
pub mod kanban;
pub mod mindmap;
pub mod table;
