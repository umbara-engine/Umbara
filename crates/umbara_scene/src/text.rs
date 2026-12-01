//! Text assets: font families (`.ufont`: a font's faces and the fonts that fill in what it
//! lacks) and text style sheets (`.utextstyle`: named styles, fonts and sprites rich text
//! names).

use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::components::{FontRef, TextureRef};

/// A font's faces: regular, bold, italic and bold italic, each a `.ttf`/`.otf` (a face it
/// lacks is made from the regular one: thickened or slanted), and fonts to take characters
/// it lacks from, in order (other alphabets, symbols). Text names the family as it would a
/// font.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct FontFamily {
    pub regular: FontRef,
    pub bold: FontRef,
    pub italic: FontRef,
    pub bold_italic: FontRef,
    pub fallbacks: Vec<FontRef>,
}

impl FontFamily {
    pub fn from_ron(text: &str) -> Result<FontFamily, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    /// Whether a font asset's `bytes` are a family (RON) rather than a font file.
    pub fn is_family(bytes: &[u8]) -> bool {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(64)]);
        head.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('(')
    }
}

/// A named style: rich text tags it stands for (`<b><size=150%><color=#fc0>`), used as
/// `<style=Name>` or as a text's whole style.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedTextStyle {
    pub name: String,
    pub tags: String,
}

/// A font rich text names (`<font=Titles>`).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedFont {
    pub name: String,
    pub font: FontRef,
}

/// A picture rich text places in its lines (`<sprite=coin>`): a texture, or a sprite
/// sheet's frame.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedSprite {
    pub name: String,
    pub texture: TextureRef,
}

/// Styles, fonts and sprites by name, for the texts that use the sheet.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyleSheet {
    pub styles: Vec<NamedTextStyle>,
    pub fonts: Vec<NamedFont>,
    pub sprites: Vec<NamedSprite>,
}

impl TextStyleSheet {
    pub fn from_ron(text: &str) -> Result<TextStyleSheet, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    /// A starting sheet: a title and an emphasis style.
    pub fn starter() -> TextStyleSheet {
        TextStyleSheet {
            styles: vec![
                NamedTextStyle {
                    name: "Title".into(),
                    tags: "<b><size=150%>".into(),
                },
                NamedTextStyle {
                    name: "Emphasis".into(),
                    tags: "<i><color=#ffd34d>".into(),
                },
            ],
            fonts: Vec::new(),
            sprites: Vec::new(),
        }
    }

    pub fn style(&self, name: &str) -> Option<&str> {
        self.styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .map(|s| s.tags.as_str())
    }

    pub fn font(&self, name: &str) -> Option<&FontRef> {
        self.fonts
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
            .map(|f| &f.font)
    }

    pub fn sprite(&self, name: &str) -> Option<&TextureRef> {
        self.sprites
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .map(|s| &s.texture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both read back as written; a family is told from a font file by its first bytes.
    #[test]
    fn text_assets_read_back() {
        let f = FontFamily {
            regular: FontRef::new("a"),
            bold: FontRef::new("b"),
            fallbacks: vec![FontRef::new("c")],
            ..Default::default()
        };
        assert_eq!(FontFamily::from_ron(&f.to_ron()), Ok(f.clone()));
        assert!(FontFamily::is_family(f.to_ron().as_bytes()));
        assert!(!FontFamily::is_family(b"\x00\x01\x00\x00\x00\x10"));
        let s = TextStyleSheet::starter();
        assert_eq!(TextStyleSheet::from_ron(&s.to_ron()), Ok(s.clone()));
        assert_eq!(s.style("title"), Some("<b><size=150%>"));
    }
}
