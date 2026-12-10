use std::collections::HashMap;

pub const DAV_NAMESPACE: &str = "DAV:";
pub const OWNCLOUD_NAMESPACE: &str = "http://owncloud.org/ns";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed;

#[derive(Debug, Clone, Default)]
struct Element {
    name: String,
    text: String,
    children: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub href: String,
    pub status: Option<u16>,
    pub collection: bool,
    props: HashMap<String, String>,
}

impl Entry {
    pub fn prop(&self, namespace: &str, name: &str) -> String {
        self.props.get(&format!("{{{namespace}}}{name}")).map(|text| crate::js::trim(text).to_owned()).unwrap_or_default()
    }
}

fn is_xml_character(code: u32) -> bool {
    if code < 0x20 {
        return code == 0x09 || code == 0x0a || code == 0x0d;
    }
    code <= 0xd7ff || ((0xe000..=0x10ffff).contains(&code) && code != 0xfffe && code != 0xffff)
}

fn decode_entity(body: &str) -> Result<String, Malformed> {
    match body {
        "amp" => return Ok("&".into()),
        "lt" => return Ok("<".into()),
        "gt" => return Ok(">".into()),
        "quot" => return Ok("\"".into()),
        "apos" => return Ok("'".into()),
        _ => {}
    }
    let number = body.strip_prefix('#').ok_or(Malformed)?;
    let code = if let Some(hex) = number.strip_prefix('x').or_else(|| number.strip_prefix('X')) {
        if hex.is_empty() || hex.len() > 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Malformed);
        }
        u32::from_str_radix(hex, 16).map_err(|_| Malformed)?
    } else {
        if number.is_empty() || number.len() > 7 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Malformed);
        }
        number.parse::<u32>().map_err(|_| Malformed)?
    };
    if !is_xml_character(code) {
        return Err(Malformed);
    }
    char::from_u32(code).map(String::from).ok_or(Malformed)
}

fn decode_text(raw: &str) -> Result<String, Malformed> {
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    loop {
        let Some(start) = raw[at..].find('&').map(|found| found + at) else {
            out.push_str(&raw[at..]);
            return Ok(out);
        };
        let end = raw[start..].find(';').map(|found| found + start).ok_or(Malformed)?;
        out.push_str(&raw[at..start]);
        out.push_str(&decode_entity(&raw[start + 1..end])?);
        at = end + 1;
    }
}

fn is_name_start(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '_' || ('\u{80}'..='\u{ffff}').contains(&character)
}

fn is_name_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-') || ('\u{80}'..='\u{ffff}').contains(&character)
}

struct Open {
    tag: String,
    element: usize,
    namespaces: HashMap<String, String>,
}

struct Reader<'a> {
    source: &'a str,
    at: usize,
    elements: Vec<Element>,
    open: Vec<Open>,
    root: Option<usize>,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    fn read(&mut self) -> Result<usize, Malformed> {
        self.at = declaration_length(self.source);
        while self.at < self.source.len() {
            let next = self.rest().find('<').map(|found| found + self.at);
            let end = next.unwrap_or(self.source.len());
            let text = decode_text(&self.source[self.at..end])?;
            self.add_text(&text)?;
            self.at = end;
            if next.is_some() {
                self.read_markup()?;
            }
        }
        match self.root {
            Some(root) if self.open.is_empty() => Ok(root),
            _ => Err(Malformed),
        }
    }

    fn add_text(&mut self, text: &str) -> Result<(), Malformed> {
        if text.is_empty() {
            return Ok(());
        }
        match self.open.last() {
            Some(parent) => {
                self.elements[parent.element].text.push_str(text);
                Ok(())
            }
            None if crate::js::trim(text).is_empty() => Ok(()),
            None => Err(Malformed),
        }
    }

    fn read_markup(&mut self) -> Result<(), Malformed> {
        if self.rest().starts_with("<!--") {
            self.at = self.end_of("-->", self.at + 4)?;
        } else if self.rest().starts_with("<![CDATA[") {
            let start = self.at + 9;
            self.at = self.end_of("]]>", start)?;
            if self.open.is_empty() {
                return Err(Malformed);
            }
            let text = self.source[start..self.at - 3].to_owned();
            self.add_text(&text)?;
        } else if self.rest().starts_with("</") {
            self.read_end_tag()?;
        } else {
            self.read_start_tag()?;
        }
        Ok(())
    }

    fn end_of(&self, marker: &str, from: usize) -> Result<usize, Malformed> {
        let found = self.source.get(from..).and_then(|rest| rest.find(marker)).ok_or(Malformed)?;
        Ok(from + found + marker.len())
    }

    fn read_end_tag(&mut self) -> Result<(), Malformed> {
        self.at += 2;
        let tag = self.name()?;
        self.skip_space();
        self.expect('>')?;
        match self.open.pop() {
            Some(open) if open.tag == tag => Ok(()),
            _ => Err(Malformed),
        }
    }

    fn read_start_tag(&mut self) -> Result<(), Malformed> {
        self.at += 1;
        let tag = self.name()?;
        let attributes = self.attributes()?;
        let self_closing = self.rest().starts_with('/');
        if self_closing {
            self.at += 1;
        }
        self.expect('>')?;
        let mut namespaces = match self.open.last() {
            Some(parent) => parent.namespaces.clone(),
            None => HashMap::from([("xml".to_owned(), XML_NAMESPACE.to_owned())]),
        };
        for (name, value) in &attributes {
            if name == "xmlns" {
                namespaces.insert(String::new(), value.clone());
            } else if let Some(prefix) = name.strip_prefix("xmlns:") {
                namespaces.insert(prefix.to_owned(), value.clone());
            }
        }
        let element = self.elements.len();
        self.elements.push(Element { name: qualified(&tag, &namespaces)?, ..Element::default() });
        match self.open.last() {
            Some(parent) => {
                let parent = parent.element;
                self.elements[parent].children.push(element);
            }
            None if self.root.is_some() => return Err(Malformed),
            None => self.root = Some(element),
        }
        if self_closing {
            return Ok(());
        }
        if self.open.len() >= MAX_DEPTH {
            return Err(Malformed);
        }
        self.open.push(Open { tag, element, namespaces });
        Ok(())
    }

    fn attributes(&mut self) -> Result<Vec<(String, String)>, Malformed> {
        let mut attributes: Vec<(String, String)> = Vec::new();
        loop {
            let spaced = self.skip_space();
            let next = self.rest().chars().next();
            if next == Some('>') || next == Some('/') {
                return Ok(attributes);
            }
            if !spaced {
                return Err(Malformed);
            }
            let name = self.name()?;
            self.skip_space();
            self.expect('=')?;
            self.skip_space();
            let quote = self.rest().chars().next().filter(|quote| *quote == '"' || *quote == '\'').ok_or(Malformed)?;
            let start = self.at + 1;
            self.at = self.end_of(&quote.to_string(), start)?;
            let value = &self.source[start..self.at - 1];
            if value.contains('<') || attributes.iter().any(|(known, _)| *known == name) {
                return Err(Malformed);
            }
            attributes.push((name, decode_text(value)?));
        }
    }

    fn name(&mut self) -> Result<String, Malformed> {
        let rest = self.rest();
        let mut chars = rest.char_indices().peekable();
        let mut end = match chars.next() {
            Some((_, first)) if is_name_start(first) => first.len_utf8(),
            _ => return Err(Malformed),
        };
        while let Some((index, character)) = chars.peek().copied() {
            if !is_name_char(character) {
                break;
            }
            end = index + character.len_utf8();
            chars.next();
        }
        if rest[end..].starts_with(':') {
            let after = &rest[end + 1..];
            let mut local = after.chars();
            if let Some(first) = local.next().filter(|first| is_name_start(*first)) {
                let mut length = first.len_utf8();
                for character in local {
                    if !is_name_char(character) {
                        break;
                    }
                    length += character.len_utf8();
                }
                end += 1 + length;
            }
        }
        self.at += end;
        Ok(rest[..end].to_owned())
    }

    fn skip_space(&mut self) -> bool {
        let length = self.rest().bytes().take_while(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n')).count();
        self.at += length;
        length > 0
    }

    fn expect(&mut self, character: char) -> Result<(), Malformed> {
        if !self.rest().starts_with(character) {
            return Err(Malformed);
        }
        self.at += character.len_utf8();
        Ok(())
    }
}

fn declaration_length(source: &str) -> usize {
    let Some(rest) = source.strip_prefix("<?xml") else { return 0 };
    if !rest.starts_with([' ', '\t', '\r', '\n']) {
        return 0;
    }
    match rest.find(['<', '>']) {
        Some(index) if index > 0 && rest[..index].ends_with('?') && rest[index..].starts_with('>') => 5 + index + 1,
        _ => 0,
    }
}

fn qualified(tag: &str, namespaces: &HashMap<String, String>) -> Result<String, Malformed> {
    let (prefix, local) = match tag.find(':') {
        Some(colon) => (&tag[..colon], &tag[colon + 1..]),
        None => ("", tag),
    };
    let namespace = namespaces.get(prefix);
    if namespace.is_none() && !prefix.is_empty() {
        return Err(Malformed);
    }
    Ok(format!("{{{}}}{local}", namespace.map(String::as_str).unwrap_or_default()))
}

fn dav(name: &str) -> String {
    format!("{{{DAV_NAMESPACE}}}{name}")
}

struct Tree {
    elements: Vec<Element>,
}

impl Tree {
    fn children_named(&self, element: usize, name: &str) -> Vec<usize> {
        let wanted = dav(name);
        self.elements[element].children.iter().copied().filter(|child| self.elements[*child].name == wanted).collect()
    }

    fn status_code(&self, element: usize) -> Result<Option<u16>, Malformed> {
        let Some(status) = self.children_named(element, "status").first().copied() else { return Ok(None) };
        let line = crate::js::trim(&self.elements[status].text);
        let rest = line.strip_prefix("HTTP/").ok_or(Malformed)?;
        let version = rest.bytes().take_while(|byte| byte.is_ascii_digit() || *byte == b'.').count();
        if version == 0 {
            return Err(Malformed);
        }
        let rest = rest[version..].strip_prefix(' ').ok_or(Malformed)?;
        let code = rest.get(..3).filter(|code| code.bytes().all(|byte| byte.is_ascii_digit())).ok_or(Malformed)?;
        let after = &rest[3..];
        if !after.is_empty() && !after.starts_with(' ') {
            return Err(Malformed);
        }
        code.parse().map(Some).map_err(|_| Malformed)
    }

    fn entry(&self, response: usize) -> Result<Entry, Malformed> {
        let href = self
            .children_named(response, "href")
            .first()
            .map(|href| crate::js::trim(&self.elements[*href].text).to_owned())
            .filter(|href| !href.is_empty())
            .ok_or(Malformed)?;
        let mut props: HashMap<String, usize> = HashMap::new();
        for propstat in self.children_named(response, "propstat") {
            match self.status_code(propstat)? {
                Some(status) if (200..=299).contains(&status) => {}
                _ => continue,
            }
            for prop in self.children_named(propstat, "prop") {
                for value in &self.elements[prop].children {
                    props.insert(self.elements[*value].name.clone(), *value);
                }
            }
        }
        let collection = props.get(&dav("resourcetype")).is_some_and(|kind| !self.children_named(*kind, "collection").is_empty());
        let status = self.status_code(response)?;
        let props = props.into_iter().map(|(name, element)| (name, self.elements[element].text.clone())).collect();
        Ok(Entry { href, status, collection, props })
    }
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>, Malformed> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| Malformed)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader { source: text, at: 0, elements: Vec::new(), open: Vec::new(), root: None };
    let root = reader.read()?;
    let tree = Tree { elements: reader.elements };
    if tree.elements[root].name != dav("multistatus") {
        return Err(Malformed);
    }
    tree.children_named(root, "response").into_iter().map(|response| tree.entry(response)).collect()
}
