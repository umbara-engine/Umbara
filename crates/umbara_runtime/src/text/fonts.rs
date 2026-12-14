//! The fonts text is set in: font files and families by GUID, loaded once (again when their
//! file changes), with the engine's Inter and emoji fonts behind every one for what it lacks.

use std::collections::HashMap;
use std::sync::Arc;

use owned_ttf_parser::{AsFaceRef, OwnedFace, PreParsedSubtables};
use umbara_assets::identity::Same;
use umbara_scene::text::FontFamily;

pub type FaceId = usize;

/// A font file's face and the measures text needs (in ems). Its tables (and its character
/// map's) are read once, as it's loaded: what's asked of it while text is laid out (whether
/// it has a character, for each one) doesn't read them again.
pub struct Face {
    parsed: PreParsedSubtables<'static, OwnedFace>,
    pub upem: f32,
    pub ascender: f32,
    /// Below the baseline: negative.
    pub descender: f32,
    pub line_gap: f32,
    pub underline: (f32, f32),
    pub strike: (f32, f32),
}

impl Face {
    fn new(data: Arc<Vec<u8>>, index: u32) -> Option<Face> {
        let parsed =
            PreParsedSubtables::from(OwnedFace::from_vec(Arc::unwrap_or_clone(data), index).ok()?);
        let f = parsed.as_face_ref();
        let upem = f32::from(f.units_per_em().max(1));
        let em = |v: i16| f32::from(v) / upem;
        let underline = f.underline_metrics().map_or((-0.1, 0.06), |m| {
            (em(m.position), em(m.thickness).max(0.03))
        });
        let strike = f.strikeout_metrics().map_or((0.3, underline.1), |m| {
            (em(m.position), em(m.thickness).max(0.03))
        });
        Some(Face {
            upem,
            ascender: em(f.ascender()),
            descender: em(f.descender()),
            line_gap: em(f.line_gap()),
            underline,
            strike,
            parsed,
        })
    }

    /// Its tables.
    pub fn ttf(&self) -> &ttf_parser::Face<'_> {
        self.parsed.as_face_ref()
    }

    pub fn shaper(&self) -> rustybuzz::Face<'_> {
        rustybuzz::Face::from_face(self.ttf().clone())
    }

    pub fn has(&self, c: char) -> bool {
        self.parsed.glyph_index(c).is_some()
    }
}

/// A font's faces (by style), and what fills in for it, in order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Family {
    pub regular: FaceId,
    pub bold: Option<FaceId>,
    pub italic: Option<FaceId>,
    pub bold_italic: Option<FaceId>,
    pub fallbacks: Vec<FaceId>,
}

/// A face picked for a style, and what's to be made up (thickened, slanted).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Styled {
    pub face: FaceId,
    pub fake_bold: bool,
    pub fake_italic: bool,
}

/// A font asset's family, and the bytes it was read from (none: the engine's).
type Loaded = (Option<Same<Vec<u8>>>, Family);

/// Every font text has used.
pub struct Fonts {
    faces: Vec<Face>,
    /// Font assets by GUID (empty: the engine's): their family, and the bytes it came from.
    families: HashMap<String, Loaded>,
    /// The engine's faces every family falls back to: Inter, then emoji.
    engine: Vec<FaceId>,
    /// Runs shaped so far, by face and direction ([`Fonts::shaped`]).
    shaped: std::sync::Mutex<HashMap<(FaceId, bool), HashMap<String, ShapedRun>>>,
}

/// A run shaped: each glyph's cluster (its first byte in the run), glyph, advance and
/// offset across and up, in the face's units.
pub type ShapedRun = Arc<[(u32, u16, i32, i32, i32)]>;

/// Runs kept shaped, at most (all forgotten past it: an interface shows far fewer).
const SHAPED_KEPT: usize = 8192;

impl Default for Fonts {
    fn default() -> Self {
        Fonts::new()
    }
}

impl Fonts {
    /// `run` shaped with face `id` (right to left when `rtl`), kept: text shown again (most
    /// of an interface, every frame) isn't shaped again, nor its face's tables read again.
    pub fn shaped(&self, id: FaceId, rtl: bool, run: &str) -> Option<ShapedRun> {
        let mut kept = self
            .shaped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = kept.get(&(id, rtl)).and_then(|runs| runs.get(run)) {
            return Some(s.clone());
        }
        let shaper = self.face(id)?.shaper();
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(run);
        buf.set_direction(if rtl {
            rustybuzz::Direction::RightToLeft
        } else {
            rustybuzz::Direction::LeftToRight
        });
        buf.guess_segment_properties();
        let shaped = rustybuzz::shape(&shaper, &[], buf);
        let out: ShapedRun = shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, pos)| {
                (
                    info.cluster,
                    info.glyph_id as u16,
                    pos.x_advance,
                    pos.x_offset,
                    pos.y_offset,
                )
            })
            .collect();
        if kept.values().map(HashMap::len).sum::<usize>() >= SHAPED_KEPT {
            kept.clear();
        }
        kept.entry((id, rtl))
            .or_default()
            .insert(run.to_owned(), out.clone());
        Some(out)
    }

    pub fn new() -> Fonts {
        let mut fonts = Fonts {
            faces: Vec::new(),
            families: HashMap::new(),
            engine: Vec::new(),
            shaped: std::sync::Mutex::default(),
        };
        let mut add = |bytes: &[u8]| {
            let f = Face::new(Arc::new(bytes.to_vec()), 0)?;
            fonts.faces.push(f);
            Some(fonts.faces.len() - 1)
        };
        let inter = add(crate::ui::INTER);
        let defaults = egui::FontDefinitions::default();
        let mut engine: Vec<FaceId> = inter.into_iter().collect();
        for name in ["NotoEmoji-Regular", "emoji-icon-font", "Ubuntu-Light"] {
            if let Some(d) = defaults.font_data.get(name)
                && let Some(id) = add(&d.font)
            {
                engine.push(id);
            }
        }
        fonts.engine = engine;
        let regular = fonts.engine.first().copied().unwrap_or(0);
        fonts.families.insert(
            String::new(),
            (
                None,
                Family {
                    regular,
                    bold: None,
                    italic: None,
                    bold_italic: None,
                    fallbacks: Vec::new(),
                },
            ),
        );
        fonts
    }

    pub fn face(&self, id: FaceId) -> Option<&Face> {
        self.faces.get(id)
    }

    /// A font file's face, loaded once per file.
    fn load_face(
        &mut self,
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        guid: &str,
    ) -> Option<FaceId> {
        if guid.is_empty() {
            return None;
        }
        let bytes = cache.font(src, guid)?;
        if FontFamily::is_family(&bytes) {
            return self.family(src, cache, guid).map(|f| f.regular);
        }
        let key = format!("face:{guid}");
        if let Some((Some(same), f)) = self.families.get(&key)
            && same.is(&bytes)
        {
            return Some(f.regular);
        }
        let face = Face::new(bytes.clone(), 0)?;
        self.faces.push(face);
        let id = self.faces.len() - 1;
        self.families.insert(
            key,
            (
                Some(Same::of(&bytes)),
                Family {
                    regular: id,
                    bold: None,
                    italic: None,
                    bold_italic: None,
                    fallbacks: Vec::new(),
                },
            ),
        );
        Some(id)
    }

    /// The family font asset `guid` is: a family file's, or a font file's alone. None if it
    /// can't be read (the engine's stands in).
    pub fn family(
        &mut self,
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        guid: &str,
    ) -> Option<Family> {
        if guid.is_empty() {
            return self.families.get("").map(|f| f.1.clone());
        }
        let bytes = cache.font(src, guid)?;
        if let Some((Some(same), f)) = self.families.get(guid)
            && same.is(&bytes)
        {
            return Some(f.clone());
        }
        let family = if FontFamily::is_family(&bytes) {
            let data = FontFamily::from_ron(&String::from_utf8_lossy(&bytes)).ok()?;
            let mut face = |r: &str| {
                // A family naming another family takes its regular face.
                (r != guid).then(|| self.load_face(src, cache, r)).flatten()
            };
            let regular = face(&data.regular.0)?;
            Family {
                regular,
                bold: face(&data.bold.0),
                italic: face(&data.italic.0),
                bold_italic: face(&data.bold_italic.0),
                fallbacks: data.fallbacks.iter().filter_map(|f| face(&f.0)).collect(),
            }
        } else {
            let regular = self.load_face(src, cache, guid)?;
            Family {
                regular,
                bold: None,
                italic: None,
                bold_italic: None,
                fallbacks: Vec::new(),
            }
        };
        self.families
            .insert(guid.to_owned(), (Some(Same::of(&bytes)), family.clone()));
        Some(family)
    }

    /// The engine's family (Inter).
    pub fn engine_family(&self) -> Family {
        self.families
            .get("")
            .map(|f| f.1.clone())
            .unwrap_or(Family {
                regular: 0,
                bold: None,
                italic: None,
                bold_italic: None,
                fallbacks: Vec::new(),
            })
    }

    /// The face `family` sets a style in, and what's to be made up.
    pub fn styled(family: &Family, bold: bool, italic: bool) -> Styled {
        let pick = match (bold, italic) {
            (true, true) => family
                .bold_italic
                .map(|f| (f, false, false))
                .or(family.bold.map(|f| (f, false, true)))
                .or(family.italic.map(|f| (f, true, false))),
            (true, false) => family.bold.map(|f| (f, false, false)),
            (false, true) => family.italic.map(|f| (f, false, false)),
            (false, false) => None,
        };
        let (face, fake_bold, fake_italic) = pick.unwrap_or((family.regular, bold, italic));
        Styled {
            face,
            fake_bold,
            fake_italic,
        }
    }

    /// The faces to look in for a character, in order: the styled face, the family's
    /// fallbacks, the engine's.
    pub fn chain(&self, family: &Family, first: FaceId) -> Vec<FaceId> {
        let mut out = vec![first];
        for f in family
            .fallbacks
            .iter()
            .chain(std::iter::once(&family.regular))
            .chain(self.engine.iter())
        {
            if !out.contains(f) {
                out.push(*f);
            }
        }
        out
    }
}
