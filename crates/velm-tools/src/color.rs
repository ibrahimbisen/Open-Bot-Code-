//! Colours: `#rgb`, `#rrggbb`, `#rrggbbaa`, or a name from Velm's own swatch grid (`crates/vellum-ui/src/color.rs`
//! `SWATCHES`), so an agent's "blue sticky" is the blue a person would pick in the app.

use vellum_doc::Color;

use crate::answer::{Failure, Outcome};

/// Name, colour. Row one is Miro's sticky pack (pastels), row two Velm's neutrals, row three its strong hues.
pub const NAMED: &[(&str, Color)] = &[
    ("yellow", Color::rgb(0xFF, 0xF7, 0x9E)),
    ("orange", Color::rgb(0xFF, 0xCE, 0x8A)),
    ("red", Color::rgb(0xFF, 0x9E, 0x9E)),
    ("pink", Color::rgb(0xF5, 0xA3, 0xD8)),
    ("violet", Color::rgb(0xD1, 0xA8, 0xF5)),
    ("blue", Color::rgb(0xA6, 0xC6, 0xFF)),
    ("cyan", Color::rgb(0x9E, 0xE5, 0xF5)),
    ("green", Color::rgb(0xA8, 0xE6, 0xB8)),
    ("white", Color::rgb(0xFF, 0xFF, 0xFF)),
    ("paper", Color::rgb(0xF2, 0xF2, 0xF2)),
    ("light_gray", Color::rgb(0xE5, 0xEA, 0xED)),
    ("gray", Color::rgb(0xB4, 0xBD, 0xC2)),
    ("mid_gray", Color::rgb(0x8B, 0x95, 0x9B)),
    ("dark_gray", Color::rgb(0x5C, 0x65, 0x6B)),
    ("black", Color::rgb(0x1A, 0x1D, 0x1F)),
    ("strong_red", Color::rgb(0xE6, 0x5B, 0x58)),
    ("strong_orange", Color::rgb(0xE8, 0x7B, 0x1F)),
    ("strong_yellow", Color::rgb(0xE3, 0xB5, 0x0B)),
    ("strong_green", Color::rgb(0x1F, 0x7A, 0x55)),
    ("teal", Color::rgb(0x00, 0xA3, 0x8C)),
    ("strong_cyan", Color::rgb(0x6F, 0xD6, 0xE6)),
    ("strong_blue", Color::rgb(0x37, 0x6F, 0xF5)),
    ("magenta", Color::rgb(0xC2, 0x3A, 0x8E)),
];

/// Every name, for the schema.
pub fn names() -> Vec<&'static str> {
    NAMED.iter().map(|(name, _)| *name).collect()
}

/// A colour from its name or hex form. `field` names the argument in the error text.
pub fn parse(text: &str, field: &str) -> Outcome<Color> {
    let wanted = text.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    let wanted = match wanted.as_str() {
        "grey" => "gray".to_owned(),
        "light_grey" => "light_gray".to_owned(),
        "dark_grey" => "dark_gray".to_owned(),
        "mid_grey" => "mid_gray".to_owned(),
        "purple" => "violet".to_owned(),
        _ => wanted,
    };
    if let Some((_, color)) = NAMED.iter().find(|(name, _)| *name == wanted) {
        return Ok(*color);
    }
    hex(&wanted).ok_or_else(|| {
        Failure::new(format!(
            "{field} must be a colour: #rrggbb, #rrggbbaa, or one of {}.",
            names().join(", ")
        ))
    })
}

fn hex(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    let nibble = |i: usize| u8::from_str_radix(digits.get(i..=i)?, 16).ok().map(|n| n * 17);
    match digits.len() {
        3 => Some(Color::rgb(nibble(0)?, nibble(1)?, nibble(2)?)),
        6 => Some(Color::rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn to_hex(color: Color) -> String {
    color.to_hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_hex_forms_parse() {
        assert_eq!(parse("Yellow", "color").unwrap(), Color::rgb(0xFF, 0xF7, 0x9E));
        assert_eq!(parse("light grey", "color").unwrap(), Color::rgb(0xE5, 0xEA, 0xED));
        assert_eq!(parse("#ABC", "color").unwrap(), Color::rgb(0xAA, 0xBB, 0xCC));
        assert_eq!(parse("#00a38c", "color").unwrap(), Color::rgb(0, 0xA3, 0x8C));
        assert_eq!(parse("#00a38c80", "color").unwrap(), Color::rgba(0, 0xA3, 0x8C, 0x80));
        let error = parse("#12", "items[0].color").unwrap_err().message;
        assert!(error.starts_with("items[0].color must be a colour"), "{error}");
        assert!(parse("#gggggg", "c").is_err());
        assert_eq!(to_hex(Color::rgb(1, 2, 3)), "#010203");
    }

    /// The names are Velm's swatches, unchanged.
    #[test]
    fn the_names_cover_the_swatch_grid() {
        assert_eq!(NAMED.len(), 23);
        assert_eq!(names().iter().collect::<std::collections::HashSet<_>>().len(), NAMED.len());
    }
}
