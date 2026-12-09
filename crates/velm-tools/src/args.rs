//! Reading tool arguments with errors that name the exact field, in the app's tool style ("items[2].x must be a
//! number."). Arguments arrive as JSON from the model; nothing here trusts their shape.

use serde_json::{Map, Value};

use crate::answer::{Failure, Outcome};

/// One JSON object of the arguments, and where it sits (`items[2]`), for error texts.
#[derive(Clone)]
pub struct Obj<'a> {
    path: String,
    map: &'a Map<String, Value>,
}

static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

impl<'a> Obj<'a> {
    /// The arguments object itself. A missing or `null` arguments value reads as `{}`.
    pub fn root(value: &'a Value) -> Outcome<Obj<'a>> {
        match value {
            Value::Object(map) => Ok(Obj { path: String::new(), map }),
            Value::Null => Ok(Obj { path: String::new(), map: &EMPTY }),
            _ => Err(Failure::new("The arguments must be a JSON object.")),
        }
    }

    /// A nested object at `path`.
    pub fn at(value: &'a Value, path: impl Into<String>) -> Outcome<Obj<'a>> {
        let path = path.into();
        match value {
            Value::Object(map) => Ok(Obj { path, map }),
            _ => Err(Failure::new(format!("{path} must be an object."))),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The object at `key`, if present.
    pub fn obj(&self, key: &str) -> Outcome<Option<Obj<'a>>> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => Obj::at(value, self.path_of(key)).map(Some),
        }
    }

    /// `items[2].x`, or `x` at the root.
    pub fn path_of(&self, key: &str) -> String {
        if self.path.is_empty() { key.to_owned() } else { format!("{}.{key}", self.path) }
    }

    /// Refuses any field not in `allowed`.
    pub fn allow(&self, allowed: &[&str]) -> Outcome<()> {
        for key in self.map.keys() {
            if !allowed.contains(&key.as_str()) {
                let place = if self.path.is_empty() { "The arguments have".to_owned() } else { format!("{} has", self.path) };
                return Err(Failure::new(format!(
                    "{place} an unknown field \"{key}\". Use only: {}.",
                    allowed.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// The raw value, `null` included.
    pub fn raw(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key)
    }

    /// The value, with `null` read as absent.
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key).filter(|v| !v.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn keys(&self) -> impl Iterator<Item = &'a String> {
        self.map.keys()
    }

    pub fn str(&self, key: &str) -> Outcome<Option<&'a str>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.as_str())),
            Some(_) => Err(Failure::new(format!("{} must be a string.", self.path_of(key)))),
        }
    }

    /// A string of at most `max` characters (`0` = no limit), and not blank when `non_empty`.
    pub fn text(&self, key: &str, max: usize, non_empty: bool) -> Outcome<Option<&'a str>> {
        let Some(text) = self.str(key)? else { return Ok(None) };
        if non_empty && text.trim().is_empty() {
            return Err(Failure::new(format!("{} must not be empty.", self.path_of(key))));
        }
        if max > 0 && text.chars().count() > max {
            return Err(Failure::new(format!("{} must be at most {max} characters.", self.path_of(key))));
        }
        Ok(Some(text))
    }

    pub fn req_str(&self, key: &str) -> Outcome<&'a str> {
        self.str(key)?.ok_or_else(|| Failure::new(format!("{} is required.", self.path_of(key))))
    }

    pub fn req_text(&self, key: &str, max: usize) -> Outcome<&'a str> {
        self.text(key, max, true)?.ok_or_else(|| Failure::new(format!("{} is required.", self.path_of(key))))
    }

    pub fn num(&self, key: &str) -> Outcome<Option<f64>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Number(n)) => match n.as_f64() {
                Some(v) if v.is_finite() => Ok(Some(v)),
                _ => Err(Failure::new(format!("{} must be a finite number.", self.path_of(key)))),
            },
            Some(_) => Err(Failure::new(format!("{} must be a number.", self.path_of(key)))),
        }
    }

    pub fn num_in(&self, key: &str, min: f64, max: f64) -> Outcome<Option<f64>> {
        match self.num(key)? {
            Some(v) if v < min || v > max => {
                Err(Failure::new(format!("{} must be between {min} and {max}.", self.path_of(key))))
            }
            other => Ok(other),
        }
    }

    pub fn int_in(&self, key: &str, min: i64, max: i64) -> Outcome<Option<i64>> {
        let Some(value) = self.get(key) else { return Ok(None) };
        let Some(v) = value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| f as i64))
        else {
            return Err(Failure::new(format!("{} must be a whole number.", self.path_of(key))));
        };
        if v < min || v > max {
            return Err(Failure::new(format!("{} must be between {min} and {max}.", self.path_of(key))));
        }
        Ok(Some(v))
    }

    pub fn bool(&self, key: &str) -> Outcome<Option<bool>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(Failure::new(format!("{} must be true or false.", self.path_of(key)))),
        }
    }

    pub fn arr(&self, key: &str) -> Outcome<Option<&'a Vec<Value>>> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Array(items)) => Ok(Some(items)),
            Some(_) => Err(Failure::new(format!("{} must be an array.", self.path_of(key)))),
        }
    }

    /// An array of `min..=max` entries.
    pub fn arr_len(&self, key: &str, min: usize, max: usize) -> Outcome<Option<&'a Vec<Value>>> {
        let Some(items) = self.arr(key)? else { return Ok(None) };
        if items.len() < min {
            return Err(Failure::new(if min == 1 {
                format!("{} must not be empty.", self.path_of(key))
            } else {
                format!("{} needs at least {min} entries.", self.path_of(key))
            }));
        }
        if items.len() > max {
            return Err(Failure::new(format!("{} can hold at most {max} entries.", self.path_of(key))));
        }
        Ok(Some(items))
    }

    /// An array of strings.
    pub fn strings(&self, key: &str, min: usize, max: usize) -> Outcome<Option<Vec<&'a str>>> {
        let Some(items) = self.arr_len(key, min, max)? else { return Ok(None) };
        items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                item.as_str().ok_or_else(|| Failure::new(format!("{}[{i}] must be a string.", self.path_of(key))))
            })
            .collect::<Outcome<Vec<_>>>()
            .map(Some)
    }

    /// One of `allowed`.
    pub fn choice(&self, key: &str, allowed: &[&'static str]) -> Outcome<Option<&'static str>> {
        let Some(text) = self.str(key)? else { return Ok(None) };
        let wanted = text.trim().to_ascii_lowercase();
        allowed.iter().copied().find(|a| *a == wanted).map(Some).ok_or_else(|| {
            Failure::new(format!("{} must be one of: {}.", self.path_of(key), allowed.join(", ")))
        })
    }
}

/// `items[3]`.
pub fn index_path(parent: &str, key: &str, index: usize) -> String {
    if parent.is_empty() { format!("{key}[{index}]") } else { format!("{parent}.{key}[{index}]") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn errors_name_the_field() {
        let value = json!({ "x": "a", "n": 2.5, "list": [1], "c": "Up" });
        let root = Obj::root(&value).unwrap();
        assert_eq!(root.num("x").unwrap_err().message, "x must be a number.");
        assert_eq!(root.int_in("n", 0, 9).unwrap_err().message, "n must be a whole number.");
        assert_eq!(root.choice("c", &["up", "down"]).unwrap(), Some("up"));
        assert_eq!(root.allow(&["x"]).unwrap_err().message, "The arguments have an unknown field \"n\". Use only: x.");
        let item = json!({ "y": true });
        let nested = Obj::at(&item, index_path("", "items", 2)).unwrap();
        assert_eq!(nested.num("y").unwrap_err().message, "items[2].y must be a number.");
        assert_eq!(nested.req_str("id").unwrap_err().message, "items[2].id is required.");
        assert_eq!(nested.allow(&["x"]).unwrap_err().message, "items[2] has an unknown field \"y\". Use only: x.");
    }

    #[test]
    fn null_reads_as_absent_but_stays_visible_raw() {
        let value = json!({ "frame": null });
        let root = Obj::root(&value).unwrap();
        assert_eq!(root.str("frame").unwrap(), None);
        assert!(root.raw("frame").is_some_and(Value::is_null));
        assert!(Obj::root(&Value::Null).unwrap().allow(&[]).is_ok());
    }
}
