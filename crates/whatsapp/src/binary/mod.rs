//! The binary XML format of WhatsApp (`WABinary` of Baileys): nodes, the encoder and the decoder.
pub mod decode;
pub mod encode;
pub mod jid;
pub mod tokens;

pub use decode::{decode_node, decode_decompressed};
pub use encode::encode_node;

use indexmap::IndexMap;

/// `BinaryNode`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Node {
    pub tag: String,
    /// In insertion order, as JavaScript objects keep them (a repeated key keeps its first place).
    pub attrs: IndexMap<String, String>,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Content {
    #[default]
    None,
    /// A string child (encoded through the token tables).
    Text(String),
    /// Raw bytes.
    Bytes(Vec<u8>),
    Nodes(Vec<Node>),
}

impl Node {
    pub fn new(tag: impl Into<String>) -> Self {
        Node {
            tag: tag.into(),
            attrs: IndexMap::new(),
            content: Content::None,
        }
    }

    pub fn attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.insert(key.into(), value.into());
        self
    }

    pub fn attr_opt(self, key: impl Into<String>, value: Option<impl Into<String>>) -> Self {
        match value {
            Some(value) => self.attr(key, value),
            None => self,
        }
    }

    pub fn children(mut self, children: Vec<Node>) -> Self {
        self.content = Content::Nodes(children);
        self
    }

    pub fn bytes(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.content = Content::Bytes(bytes.into());
        self
    }

    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.content = Content::Text(text.into());
        self
    }

    pub fn get_attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }

    /// `getAllBinaryNodeChildren`.
    pub fn all_children(&self) -> &[Node] {
        match &self.content {
            Content::Nodes(nodes) => nodes,
            _ => &[],
        }
    }

    /// `getBinaryNodeChild`.
    pub fn child(&self, tag: &str) -> Option<&Node> {
        self.all_children().iter().find(|n| n.tag == tag)
    }

    /// `getBinaryNodeChildren`.
    pub fn children_by_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.all_children().iter().filter(move |n| n.tag == tag)
    }

    /// The content as bytes (`Buffer.from(content)`): bytes as they are, text as UTF-8.
    pub fn content_bytes(&self) -> Option<&[u8]> {
        match &self.content {
            Content::Bytes(bytes) => Some(bytes),
            Content::Text(text) => Some(text.as_bytes()),
            _ => None,
        }
    }

    /// `getBinaryNodeChildBuffer`: only a bytes child counts (not a string one).
    pub fn child_bytes(&self, tag: &str) -> Option<&[u8]> {
        match &self.child(tag)?.content {
            Content::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// The content as text (`content.toString()` of a Buffer or string).
    pub fn content_string(&self) -> Option<String> {
        match &self.content {
            Content::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            Content::Text(text) => Some(text.clone()),
            _ => None,
        }
    }

    /// `getBinaryNodeChildString`.
    pub fn child_string(&self, tag: &str) -> Option<String> {
        self.child(tag).and_then(Node::content_string)
    }

    /// `getBinaryNodeChildUInt(node, tag, length)`: big-endian unsigned integer of the child's bytes.
    pub fn child_uint(&self, tag: &str, length: usize) -> Option<u64> {
        let bytes = self.child_bytes(tag)?;
        Some(read_uint_be(bytes, length))
    }
}

/// `bufferToUInt(buffer, length)`.
pub fn read_uint_be(bytes: &[u8], length: usize) -> u64 {
    let mut value = 0u64;
    for byte in bytes.iter().take(length) {
        value = value.wrapping_mul(256).wrapping_add(*byte as u64);
    }
    value
}

/// Errors of the codec.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BinaryError {
    #[error("end of stream")]
    EndOfStream,
    #[error("invalid node")]
    InvalidNode,
    #[error("{0}")]
    Invalid(String),
    #[error("could not inflate a compressed node")]
    Inflate,
}

/// `assertNodeErrorFree`: an `error` child makes the node a failure with its code and text.
pub fn node_error(node: &Node) -> Option<(Option<u16>, String)> {
    let error = node.child("error")?;
    let code = error.get_attr("code").and_then(|c| c.trim().parse::<u16>().ok());
    let text = error
        .get_attr("text")
        .filter(|t| !t.is_empty())
        .unwrap_or("Unknown error")
        .to_string();
    Some((code, text))
}

/// `binaryNodeToString`-like debug text; used in logs and test failures only.
pub fn node_to_string(node: &Node) -> String {
    let attrs: Vec<String> = node
        .attrs
        .iter()
        .map(|(k, v)| format!(" {k}='{v}'"))
        .collect();
    let inner = match &node.content {
        Content::None => return format!("<{}{}/>", node.tag, attrs.join("")),
        Content::Text(text) => text.clone(),
        Content::Bytes(bytes) => format!("[{} bytes]", bytes.len()),
        Content::Nodes(nodes) => nodes.iter().map(node_to_string).collect::<Vec<_>>().join(""),
    };
    format!("<{}{}>{}</{}>", node.tag, attrs.join(""), inner, node.tag)
}
