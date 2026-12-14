//! Interface text: rich text read ([`rich`]), fonts and families ([`fonts`]), shaping and
//! layout ([`layout`]), and the glyphs drawn sharp at any size from multi-channel distance
//! fields ([`msdf`], [`atlas`]).

pub mod atlas;
pub mod fonts;
pub mod layout;
pub mod msdf;
pub mod rich;

pub use fonts::{FaceId, Family, Fonts};
pub use layout::{LaidTexts, Overflow, PlacedGlyph, TextLayout, TextSettings, VAlign, layout};
pub use rich::Align;

/// The fonts and the glyph atlas: what laying text out and drawing it share; and the texts
/// laid out.
#[derive(Default)]
pub struct TextEngine {
    pub fonts: Fonts,
    pub atlas: atlas::Atlas,
    pub laid: LaidTexts,
}
