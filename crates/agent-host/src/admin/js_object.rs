//! A JavaScript plain object with string values of any kind: the key order of `Object.entries` / `JSON.stringify`
//! (array-index keys first, ascending; then the other keys in insertion order). An existing key keeps its place when
//! it is set again; a deleted key loses it.
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct JsObject {
    /// In insertion order; [`JsObject::iter`] gives the JS order.
    entries: Vec<(String, Value)>,
}

/// An array index key: `"0"` or a canonical decimal integer without a leading zero, at most 2^32 - 2.
pub fn is_array_index(key: &str) -> bool {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if key.len() > 1 && key.starts_with('0') {
        return false;
    }
    key.parse::<u64>().is_ok_and(|n| n <= 4_294_967_294)
}

impl JsObject {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    pub fn insert(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries in JavaScript order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        let mut indices: Vec<&(String, Value)> = self.entries.iter().filter(|(k, _)| is_array_index(k)).collect();
        indices.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
        let rest = self.entries.iter().filter(|(k, _)| !is_array_index(k));
        indices.into_iter().chain(rest).map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(k, _)| k)
    }

    /// A JSON object in JavaScript order (needs `serde_json/preserve_order`).
    pub fn to_json(&self) -> Value {
        Value::Object(self.iter().map(|(k, v)| (k.clone(), v.clone())).collect::<Map<String, Value>>())
    }

    /// From a parsed JSON object: the keys in the file's order, as `JSON.parse` inserts them.
    pub fn from_map(map: &Map<String, Value>) -> Self {
        let mut object = Self::new();
        for (k, v) in map {
            object.insert(k.clone(), v.clone());
        }
        object
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn javascript_key_order() {
        let mut object = JsObject::new();
        object.insert("b", json!(1));
        object.insert("10", json!(2));
        object.insert("a", json!(3));
        object.insert("2", json!(4));
        object.insert("01", json!(5));
        object.insert("4294967295", json!(6));
        object.insert("b", json!(7));
        assert_eq!(
            object.to_json().to_string(),
            r#"{"2":4,"10":2,"b":7,"a":3,"01":5,"4294967295":6}"#
        );
        object.remove("b");
        object.insert("b", json!(8));
        assert_eq!(object.keys().cloned().collect::<Vec<_>>(), ["2", "10", "a", "01", "4294967295", "b"]);
    }
}
