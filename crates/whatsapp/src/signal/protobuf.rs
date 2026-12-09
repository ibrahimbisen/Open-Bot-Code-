//! The small protobuf reader and writer of `signal/protobuf.ts` (only varint and bytes fields).
use super::SignalError;
use std::collections::HashMap;

#[derive(Default)]
pub struct ProtoWriter {
    out: Vec<u8>,
}

impl ProtoWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn uint32(mut self, field: u32, value: u32) -> Self {
        self.varint((field as u64) * 8);
        self.varint(value as u64);
        self
    }

    pub fn bytes(mut self, field: u32, value: &[u8]) -> Self {
        self.varint((field as u64) * 8 + 2);
        self.varint(value.len() as u64);
        self.out.extend_from_slice(value);
        self
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }

    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.out.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        self.out.push(value as u8);
    }
}

#[derive(Debug, Clone)]
enum Value {
    Varint(u32),
    Bytes(Vec<u8>),
}

/// The fields of a message: for each field number, its values in order (the last one wins for singular reads).
pub struct ProtoFields {
    fields: HashMap<u32, Vec<Value>>,
}

fn proto_err(text: impl Into<String>) -> SignalError {
    SignalError::Protobuf(text.into())
}

impl ProtoFields {
    pub fn parse(buffer: &[u8]) -> Result<Self, SignalError> {
        let mut offset = 0usize;
        let mut fields: HashMap<u32, Vec<Value>> = HashMap::new();
        let read_varint = |offset: &mut usize| -> Result<u64, SignalError> {
            let mut result = 0u64;
            let mut shift = 0u32;
            for _ in 0..10 {
                let Some(byte) = buffer.get(*offset) else {
                    return Err(proto_err("Protobuf: truncated varint"));
                };
                *offset += 1;
                // The TypeScript adds with floating-point scale; past 2^53 it loses bits, but the fields read
                // here are uint32, taken modulo 2^32 below, so the low 32 bits match.
                if shift < 64 {
                    result = result.wrapping_add(((byte & 0x7f) as u64) << shift);
                }
                if byte & 0x80 == 0 {
                    return Ok(result);
                }
                shift += 7;
            }
            Err(proto_err("Protobuf: varint too long"))
        };
        while offset < buffer.len() {
            let tag = read_varint(&mut offset)?;
            let field = (tag / 8) as u32;
            let wire_type = tag % 8;
            if field == 0 {
                return Err(proto_err("Protobuf: field number 0"));
            }
            let value = match wire_type {
                0 => Value::Varint((read_varint(&mut offset)? % (1u64 << 32)) as u32),
                2 => {
                    let length = read_varint(&mut offset)? as usize;
                    if offset.checked_add(length).is_none_or(|end| end > buffer.len()) {
                        return Err(proto_err("Protobuf: truncated bytes field"));
                    }
                    let value = buffer[offset..offset + length].to_vec();
                    offset += length;
                    Value::Bytes(value)
                }
                1 | 5 => {
                    offset += if wire_type == 1 { 8 } else { 4 };
                    if offset > buffer.len() {
                        return Err(proto_err("Protobuf: truncated fixed field"));
                    }
                    continue;
                }
                other => {
                    return Err(proto_err(format!(
                        "Protobuf: unsupported wire type {other}"
                    )));
                }
            };
            fields.entry(field).or_default().push(value);
        }
        Ok(Self { fields })
    }

    pub fn uint32(&self, field: u32) -> Result<Option<u32>, SignalError> {
        match self.fields.get(&field).and_then(|values| values.last()) {
            None => Ok(None),
            Some(Value::Varint(value)) => Ok(Some(*value)),
            Some(Value::Bytes(_)) => Err(proto_err(format!(
                "Protobuf field {field}: expected a varint"
            ))),
        }
    }

    pub fn bytes(&self, field: u32) -> Result<Option<Vec<u8>>, SignalError> {
        match self.fields.get(&field).and_then(|values| values.last()) {
            None => Ok(None),
            Some(Value::Bytes(value)) => Ok(Some(value.clone())),
            Some(Value::Varint(_)) => Err(proto_err(format!(
                "Protobuf field {field}: expected bytes"
            ))),
        }
    }

    pub fn repeated_bytes(&self, field: u32) -> Result<Vec<Vec<u8>>, SignalError> {
        self.fields
            .get(&field)
            .map(|values| {
                values
                    .iter()
                    .map(|value| match value {
                        Value::Bytes(bytes) => Ok(bytes.clone()),
                        Value::Varint(_) => Err(proto_err(format!(
                            "Protobuf field {field}: expected bytes"
                        ))),
                    })
                    .collect()
            })
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    pub fn require_uint32(&self, field: u32, name: &str) -> Result<u32, SignalError> {
        self.uint32(field)?
            .ok_or_else(|| proto_err(format!("Protobuf: missing {name}")))
    }

    pub fn require_bytes(&self, field: u32, name: &str) -> Result<Vec<u8>, SignalError> {
        self.bytes(field)?
            .ok_or_else(|| proto_err(format!("Protobuf: missing {name}")))
    }
}
