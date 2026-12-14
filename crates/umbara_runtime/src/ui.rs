//! The game's interface: canvases and their UI elements, laid out on the screen ([`layout`]),
//! used with the pointer, the keyboard and gamepads ([`interact`]) and painted with egui's
//! painter ([`paint`]), in the editor's Game view and in the player alike.
//!
//! Layout is in screen pixels from the top left. A canvas fills the screen and scales its
//! reference pixels so its reference height fills the screen's height; a world canvas is
//! where its entity shows, as big as it is there, facing the camera (under the screen's).
//!
//! Elements under the pointer hear it (`on_pointer_enter`, `on_pointer_down`, drags…): the
//! topmost element that takes the pointer, or (when its scripts don't listen) its parents.

use std::collections::HashMap;

use egui::{Color32, Pos2, Rect, Stroke, pos2, vec2};
use umbara_assets::identity::Same;
use umbara_scene::components::{
    BackgroundBlur, GradientKind, OutlinePosition, TextOverflow, UiEffects, UiFillMethod,
    UiFillOrigin, UiImageType,
};
use umbara_scene::components::{
    Canvas, CanvasMode, LayoutAlign, LayoutDirection, Rgba, TextAlign, TextVAlign, UiButton,
    UiDropdown, UiGroup, UiImage, UiInputField, UiLayout, UiMask, UiRect, UiScroll, UiSlider,
    UiText, UiToggle,
};
use umbara_scene::{Entity, Scene};

/// What a UI element draws, where (pixels), and what it's cut to.
#[derive(Clone, Debug, PartialEq)]
pub struct UiItem {
    pub entity: Entity,
    pub rect: Rect,
    pub clip: Rect,
    pub kind: UiKind,
    /// The scroll area it's in, if any.
    pub scroll: Option<Entity>,
    /// Pixels per reference pixel where it is (its canvas's scale).
    pub scale: f32,
    /// The rounded or soft mask it's cut to beyond its clip rectangle, if any.
    pub mask: Option<MaskShape>,
}

impl UiItem {
    /// It shows at `p` (pixels): inside its clip rectangle and its mask.
    pub fn shows(&self, p: Pos2) -> bool {
        self.clip.contains(p) && self.mask.is_none_or(|m| m.distance(p) <= 0.0)
    }
}

/// A [`UiMask`]'s shape: a rectangle, its corner radius and how far in its edge fades
/// (pixels where it's laid out, or points where it's drawn).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskShape {
    pub rect: Rect,
    pub radius: f32,
    pub softness: f32,
}

impl MaskShape {
    /// Its rectangle's own cut does all of it (no rounded corners, no soft edge).
    fn plain(&self) -> bool {
        self.radius <= 0.0 && self.softness <= 0.0
    }

    /// The radius it's drawn with: no more than half its smaller side.
    fn corner(&self) -> f32 {
        self.radius.clamp(
            0.0,
            (self.rect.width().min(self.rect.height()) * 0.5).max(0.0),
        )
    }

    /// How far `p` is outside it (negative: inside), as the shaders measure it.
    pub fn distance(&self, p: Pos2) -> f32 {
        let c = self.rect.center();
        let h = self.rect.size() * 0.5;
        let r = self.corner();
        let q = vec2((p.x - c.x).abs() - h.x + r, (p.y - c.y).abs() - h.y + r);
        vec2(q.x.max(0.0), q.y.max(0.0)).length() + q.x.max(q.y).min(0.0) - r
    }

    /// How much of `p` it shows (0 to 1), `aa` its edge's antialiasing (a pixel).
    pub fn coverage(&self, p: Pos2, aa: f32) -> f32 {
        ((0.5 * aa - self.distance(p)) / (self.softness.max(0.0) + aa)).clamp(0.0, 1.0)
    }

    /// The lines it's cut along: each a direction out of it and how far along that its edge
    /// is (its rectangle's sides and, round each rounded corner, lines touching the curve).
    fn edges(&self) -> Vec<(egui::Vec2, f32)> {
        let r = self.corner();
        let steps = if r > 0.0 { 8 } else { 1 };
        let (lo, hi) = (self.rect.min + vec2(r, r), self.rect.max - vec2(r, r));
        let corners = [
            (pos2(hi.x, lo.y), -90.0_f32),
            (pos2(hi.x, hi.y), 0.0),
            (pos2(lo.x, hi.y), 90.0),
            (pos2(lo.x, lo.y), 180.0),
        ];
        let mut out = Vec::new();
        for (c, start) in corners {
            for k in 0..steps {
                let a = (start + 90.0 * k as f32 / steps as f32).to_radians();
                let n = vec2(a.cos(), a.sin());
                out.push((n, n.dot(c.to_vec2()) + r));
            }
        }
        out
    }

    /// In points where it's drawn.
    fn to_points(self, map: &dyn Fn(Rect) -> Rect, to_points: f32) -> MaskShape {
        MaskShape {
            rect: map(self.rect),
            radius: self.radius * to_points,
            softness: self.softness * to_points,
        }
    }

    /// For the shaders (in points; `ppp` pixels a point).
    fn uniform(&self, ppp: f32) -> gpu::MaskUniform {
        let r = self.rect;
        [
            r.min.x,
            r.min.y,
            r.max.x,
            r.max.y,
            self.corner(),
            self.softness.max(0.0),
            1.0,
            ppp,
        ]
    }
}

/// How a text is set beyond its font, size and alignment ([`UiText`]'s other settings), in
/// pixels where it's measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLook {
    pub rich: bool,
    /// A text style sheet's GUID, and the style of it over the whole text.
    pub style_sheet: String,
    pub style: String,
    pub overflow: TextOverflow,
    /// The smallest and biggest size (pixels), when sized to fit.
    pub auto_size: Option<(f32, f32)>,
    /// Ems, ems, lines.
    pub character_spacing: f32,
    pub word_spacing: f32,
    pub line_spacing: f32,
    /// Pixels.
    pub paragraph_spacing: f32,
    pub visible: Option<usize>,
}

/// An element's effects ([`UiEffects`]), in pixels where it is; colours straight sRGB with
/// their opacity, 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiFx {
    /// Colour, offset (x, y), softness, spread.
    pub shadow: Option<([f32; 4], [f32; 2], f32, f32)>,
    /// Colour, width, placement (-1 inside, 0 centred, 1 outside).
    pub outline: Option<([f32; 4], f32, f32)>,
    /// Colour, size.
    pub glow: Option<([f32; 4], f32)>,
    pub inner_shadow: Option<([f32; 4], f32)>,
    pub gradient: Option<GradientFx>,
    pub backdrop: Option<BackdropFx>,
}

/// A gradient's colours and opacity (straight sRGB bytes) at [`RAMP`] points along it.
pub type Ramp = [[u8; 4]; RAMP];
pub const RAMP: usize = 256;

/// A gradient fill: its colours, kind (1 linear, 2 radial) and direction (linear).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientFx {
    pub ramp: Ramp,
    pub kind: f32,
    pub dir: [f32; 2],
}

impl GradientFx {
    /// Where `pos` is along it (0 to 1) in `rect`.
    pub fn at(&self, pos: Pos2, rect: Rect) -> f32 {
        let f = ((pos - rect.min) / rect.size().max(vec2(1.0, 1.0)))
            .clamp(vec2(0.0, 0.0), vec2(1.0, 1.0));
        if self.kind > 1.5 {
            ((f - vec2(0.5, 0.5)).length() * 2.0).min(1.0)
        } else {
            let d = self.dir;
            (((f.x - 0.5) * d[0] + (f.y - 0.5) * d[1]) / (d[0].abs() + d[1].abs()).max(1e-3) + 0.5)
                .clamp(0.0, 1.0)
        }
    }

    /// Its colour at `t` (0 to 1), as the GPU's filtering mixes the ramp.
    pub fn color(&self, t: f32) -> [f32; 4] {
        let x = (t.clamp(0.0, 1.0) * RAMP as f32 - 0.5).clamp(0.0, (RAMP - 1) as f32);
        let i = x.floor() as usize;
        let j = (i + 1).min(RAMP - 1);
        let k = x - i as f32;
        std::array::from_fn(|c| {
            let (a, b) = (f32::from(self.ramp[i][c]), f32::from(self.ramp[j][c]));
            (a + (b - a) * k) / 255.0
        })
    }
}

/// A gradient sampled into a ramp.
pub fn ramp(g: &umbara_scene::curves::Gradient) -> Ramp {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    std::array::from_fn(|i| {
        let (c, a) = g.evaluate((i as f32 + 0.5) / RAMP as f32);
        [b(c.r), b(c.g), b(c.b), b(a)]
    })
}

/// What's behind an element: kind (1 blur, 2 glass), blur radius, saturation, tint (its
/// amount in alpha); for glass, its rim's bend and width (pixels), the colours' split, its
/// highlight and the light's direction (screen, y down).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BackdropFx {
    pub kind: f32,
    pub radius: f32,
    pub saturation: f32,
    pub tint: [f32; 4],
    pub refraction: f32,
    pub rim: f32,
    pub dispersion: f32,
    pub highlight: f32,
    pub light: f32,
    /// How much of it shows (its groups' alpha): 0 none.
    pub opacity: f32,
}

/// `e`'s effects, at `scale` pixels a reference pixel, faded with its groups (`alpha`): a
/// group at 0 shows none of them, the blurred picture behind included.
fn effects(scene: &Scene, e: Entity, scale: f32, alpha: f32) -> Option<Box<UiFx>> {
    let fx = scene.get_ref::<UiEffects>(e).filter(|f| f.enabled)?;
    let alpha = alpha.clamp(0.0, 1.0);
    let straight = |c: Rgba| [c.r, c.g, c.b, c.a.clamp(0.0, 1.0) * alpha];
    let s = scale;
    let out = UiFx {
        shadow: fx.shadow.then(|| {
            (
                straight(fx.shadow_color),
                [fx.shadow_offset.x * s, fx.shadow_offset.y * s],
                fx.shadow_softness.max(0.0) * s,
                fx.shadow_spread * s,
            )
        }),
        outline: fx.outline.then(|| {
            (
                straight(fx.outline_color),
                fx.outline_width.max(0.0) * s,
                match fx.outline_position {
                    OutlinePosition::Inside => -1.0,
                    OutlinePosition::Center => 0.0,
                    OutlinePosition::Outside => 1.0,
                },
            )
        }),
        glow: fx
            .glow
            .then(|| (straight(fx.glow_color), fx.glow_size.max(0.0) * s)),
        inner_shadow: fx.inner_shadow.then(|| {
            (
                straight(fx.inner_shadow_color),
                fx.inner_shadow_size.max(0.0) * s,
            )
        }),
        gradient: fx.gradient.then(|| {
            let a = fx.gradient_angle.to_radians();
            GradientFx {
                ramp: ramp(&fx.gradient_colors),
                kind: match fx.gradient_kind {
                    GradientKind::Linear => 1.0,
                    GradientKind::Radial => 2.0,
                },
                dir: [a.cos(), a.sin()],
            }
        }),
        backdrop: match fx.background_blur {
            BackgroundBlur::None => None,
            k => Some(BackdropFx {
                kind: if k == BackgroundBlur::Glass { 2.0 } else { 1.0 },
                radius: fx.blur_radius.max(0.0) * s,
                saturation: fx.backdrop_saturation.max(0.0),
                tint: [
                    fx.tint_color.r,
                    fx.tint_color.g,
                    fx.tint_color.b,
                    fx.tint_color.a.clamp(0.0, 1.0),
                ],
                refraction: fx.refraction * s,
                rim: fx.rim_width.max(0.0) * s,
                dispersion: fx.dispersion.clamp(0.0, 1.0),
                highlight: fx.highlight.clamp(0.0, 1.0),
                light: fx.light_angle.to_radians(),
                opacity: alpha,
            }),
        },
    };
    Some(Box::new(out))
}

/// How an image covers its rectangle ([`UiImage`]'s type and its settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageLook {
    pub kind: UiImageType,
    pub preserve_aspect: bool,
    /// Sliced: the texture's borders (its pixels): left, right, top, bottom.
    pub border: [f32; 4],
    pub fill_center: bool,
    /// Screen pixels a texture pixel takes (Sliced and Tiled).
    pub pixel_scale: f32,
    pub fill_method: UiFillMethod,
    pub fill_origin: UiFillOrigin,
    pub fill_amount: f32,
    pub clockwise: bool,
}

impl Default for ImageLook {
    fn default() -> Self {
        ImageLook {
            kind: UiImageType::Simple,
            preserve_aspect: false,
            border: [0.0; 4],
            fill_center: true,
            pixel_scale: 1.0,
            fill_method: UiFillMethod::Horizontal,
            fill_origin: UiFillOrigin::Left,
            fill_amount: 1.0,
            clockwise: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiKind {
    /// A texture (by reference; none: a plain colour), tinted.
    Image {
        texture: String,
        color: Color32,
        radius: f32,
        /// It takes the pointer (see `UiImage::raycast_target`).
        blocks: bool,
        look: ImageLook,
        fx: Option<Box<UiFx>>,
    },
    Text {
        text: String,
        /// A font's GUID; empty: the engine's.
        font: String,
        /// Pixels.
        size: f32,
        color: Color32,
        align: TextAlign,
        vertical_align: TextVAlign,
        wrap: bool,
        look: Box<TextLook>,
        fx: Option<Box<UiFx>>,
    },
    Toggle {
        on: bool,
        color: Color32,
        check: Color32,
    },
    Slider {
        /// 0 to 1 along it.
        t: f32,
        track: Color32,
        fill: Color32,
        handle: Color32,
    },
    Input {
        text: String,
        placeholder: String,
        font: String,
        size: f32,
        color: Color32,
        background: Color32,
        /// Being typed into: the caret shows.
        editing: bool,
    },
    /// A dropdown: the option chosen, and an arrow.
    Dropdown {
        text: String,
        font: String,
        size: f32,
        color: Color32,
        background: Color32,
        open: bool,
    },
    /// An option of an open dropdown's list (from 0).
    DropdownOption {
        index: u32,
        text: String,
        font: String,
        size: f32,
        color: Color32,
        background: Color32,
    },
    /// A UI Line: its strokes, fill and markers as drawn.
    Line(Box<crate::ui_line::LineShape>),
    /// The element the keyboard or a gamepad has selected.
    Focus,
    /// Where an interactable element or a scroll area takes the pointer (drawn as nothing).
    Hit,
}

/// Where the pointer and the keyboard are in the interface, between frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiState {
    pub hovered: Option<Entity>,
    pub pressed: Option<Entity>,
    /// Selected by the keyboard or a gamepad (and by clicks): what Submit acts on.
    pub focused: Option<Entity>,
    /// The input field being typed into.
    pub editing: Option<Entity>,
    /// The slider being dragged.
    dragging: Option<Entity>,
    down: bool,
    /// The focus shows: it was moved with the keyboard or a gamepad.
    show_focus: bool,
    /// The pointer is over the interface: the game shouldn't take its clicks.
    pub over_ui: bool,
    /// The dropdown whose list is open, and its option under the pointer or the keys.
    pub open_dropdown: Option<Entity>,
    pub highlight: Option<u32>,
    pressed_option: Option<u32>,
    /// The pointer's events: the element under it, the one it was pressed on and where,
    /// where it was last frame, and the element being dragged.
    pub pointer_target: Option<Entity>,
    press_target: Option<Entity>,
    press_at: Option<Pos2>,
    last_pointer: Option<Pos2>,
    drag_target: Option<Entity>,
}

/// What the interface reads this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiInput {
    /// The pointer (pixels; `None` outside the game), its main button, the wheel (notches).
    pub pointer: Option<Pos2>,
    pub down: bool,
    pub wheel: f32,
    /// Text typed this frame, and Backspace presses.
    pub text: String,
    pub backspace: u32,
    /// The arrows, a d-pad or a stick: a step that way (x right, y down).
    pub navigate: Option<(i8, i8)>,
    /// Enter, Space or a gamepad's south button.
    pub submit: bool,
    /// Whether that was Space alone: in a field being typed into, it types a space (the
    /// text has it) and doesn't end the typing.
    pub submit_is_space: bool,
}

/// What happened to an element, for its scripts.
#[derive(Clone, Debug, PartialEq)]
pub struct UiEvent {
    pub entity: Entity,
    pub kind: UiEventKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiEventKind {
    /// A button was clicked (`on_click`).
    Click,
    /// A toggle, slider or input field changed (`on_value_changed(value)`).
    Value(UiValue),
    /// Enter in an input field (`on_submit(text)`).
    Submit(String),
    /// What the pointer did to an element (`on_pointer_enter(pointer)`, `on_drag`…).
    Pointer(PointerEvent, PointerData),
    /// A rich text link was clicked (`on_link(id)`).
    Link(String),
}

/// What the pointer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEvent {
    Enter,
    Exit,
    Down,
    Up,
    /// Pressed and released over it, without dragging.
    Click,
    BeginDrag,
    Drag,
    EndDrag,
}

impl PointerEvent {
    /// The script function that hears it.
    pub fn callback(self) -> &'static str {
        match self {
            PointerEvent::Enter => "on_pointer_enter",
            PointerEvent::Exit => "on_pointer_exit",
            PointerEvent::Down => "on_pointer_down",
            PointerEvent::Up => "on_pointer_up",
            PointerEvent::Click => "on_pointer_click",
            PointerEvent::BeginDrag => "on_begin_drag",
            PointerEvent::Drag => "on_drag",
            PointerEvent::EndDrag => "on_end_drag",
        }
    }
}

/// Where the pointer is (screen pixels) and how far it moved since the last event (in the
/// element's reference pixels: what moves its UI Rect along).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerData {
    pub position: Pos2,
    pub delta: egui::Vec2,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Bool(bool),
    Number(f32),
    Text(String),
}

/// `c` with its opacity times `alpha`.
fn color32(c: Rgba, alpha: f32) -> Color32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    Color32::from_rgba_unmultiplied(b(c.r), b(c.g), b(c.b), b(c.a * alpha))
}

/// Where `r` puts its element in `parent` (pixels), its sizes scaled by `scale`.
pub fn place(r: &UiRect, parent: Rect, scale: f32) -> Rect {
    let p = parent.size();
    let amin = parent.min + vec2(r.anchor_min.x * p.x, r.anchor_min.y * p.y);
    let amax = parent.min + vec2(r.anchor_max.x * p.x, r.anchor_max.y * p.y);
    let size = (amax - amin) + vec2(r.size.x, r.size.y) * scale;
    let size = vec2(size.x.max(0.0), size.y.max(0.0));
    let pivot = vec2(r.pivot.x, r.pivot.y);
    let anchor_point = amin + (amax - amin) * pivot;
    let at = anchor_point + vec2(r.position.x, r.position.y) * scale;
    Rect::from_min_size(at - size * pivot, size)
}

/// Whether `e` reacts to the pointer and the keyboard (an enabled, interactable button,
/// toggle, slider or input field).
pub fn interactable(scene: &Scene, e: Entity) -> bool {
    scene
        .get_ref::<UiButton>(e)
        .is_some_and(|b| b.enabled && b.interactable)
        || scene
            .get_ref::<UiToggle>(e)
            .is_some_and(|b| b.enabled && b.interactable)
        || scene
            .get_ref::<UiSlider>(e)
            .is_some_and(|b| b.enabled && b.interactable)
        || scene
            .get_ref::<UiInputField>(e)
            .is_some_and(|b| b.enabled && b.interactable)
        || scene
            .get_ref::<UiDropdown>(e)
            .is_some_and(|b| b.enabled && b.interactable)
}

/// Every UI element to draw on a `screen` (pixels), in drawing order: canvases by their sort
/// order, then the hierarchy's order (children over their parent).
pub fn layout(scene: &Scene, screen: [f32; 2], state: &UiState) -> Vec<UiItem> {
    let _s = umbara_assets::profile::scope("Interface: Layout");
    let mut canvases: Vec<(i32, Entity, Canvas)> = scene
        .active_with::<Canvas>()
        .into_iter()
        .filter_map(|e| {
            let c = scene.get::<Canvas>(e).filter(|c| c.enabled)?;
            Some((c.sort_order, e, c))
        })
        .collect();
    canvases.sort_by_key(|(order, _, _)| *order);
    let full = Rect::from_min_size(Pos2::ZERO, vec2(screen[0], screen[1]));
    let mut out = Vec::new();
    // World canvases first (the farthest first), under the screen's.
    let view = scene
        .main_camera()
        .and_then(|cam| umbara_scene::camera::CameraView::of(scene, cam, screen).map(|v| (cam, v)));
    let mut world: Vec<(f32, Entity, Rect, f32)> = Vec::new();
    for (_, e, c) in canvases
        .iter()
        .filter(|c| c.2.render_mode == CanvasMode::World)
    {
        let Some((cam, v)) = &view else {
            continue;
        };
        let at = scene.global_matrix(*e).transform_point3(glam::Vec3::ZERO);
        let up = scene
            .global_matrix(*cam)
            .transform_vector3(glam::Vec3::Y)
            .normalize_or(glam::Vec3::Y);
        let (Some(p), Some(q)) = (v.world_to_screen(at), v.world_to_screen(at + up)) else {
            continue;
        };
        if p.z <= v.near {
            continue;
        }
        let per_meter = (q.truncate() - p.truncate()).length();
        let scale = per_meter / c.pixels_per_unit.max(1e-3);
        let rect = Rect::from_center_size(
            pos2(p.x, p.y),
            vec2(c.reference_width, c.reference_height) * scale,
        );
        world.push((p.z, *e, rect, scale));
    }
    world.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, e, rect, scale) in world {
        let ctx = Frame::new(scale, state, full);
        children(scene, e, rect, &ctx, &mut out);
    }
    for (_, e, c) in canvases
        .iter()
        .filter(|c| c.2.render_mode == CanvasMode::Screen)
    {
        let scale = c.screen_scale(screen);
        let ctx = Frame::new(scale, state, full);
        children(scene, *e, full, &ctx, &mut out);
    }
    // An open dropdown's list, over everything.
    if let Some(d) = state.open_dropdown
        && let Some(dd) = scene.get_ref::<UiDropdown>(d).filter(|d| d.enabled)
        && let Some(item) = out
            .iter()
            .find(|i| i.entity == d && matches!(i.kind, UiKind::Dropdown { .. }))
            .cloned()
    {
        let r = item.rect;
        let n = dd.options.len() as f32;
        let below = r.bottom() + r.height() * n <= screen[1] || r.top() - r.height() * n < 0.0;
        for (i, text) in dd.options.iter().enumerate() {
            let k = i as f32;
            let top = if below {
                r.bottom() + r.height() * k
            } else {
                r.top() - r.height() * (n - k)
            };
            let lit = state.highlight == Some(i as u32);
            out.push(UiItem {
                entity: d,
                mask: None,
                rect: Rect::from_min_size(pos2(r.left(), top), r.size()),
                clip: full,
                kind: UiKind::DropdownOption {
                    index: i as u32,
                    text: text.clone(),
                    font: dd.font.0.clone(),
                    size: (dd.font_size * item.scale).max(1.0),
                    color: color32(dd.text_color, 1.0),
                    background: color32(
                        if lit {
                            dd.highlight_color
                        } else {
                            dd.list_color
                        },
                        1.0,
                    ),
                },
                scroll: None,
                scale: item.scale,
            });
        }
    }
    out
}

/// What an element's children are laid out with.
#[derive(Clone, Copy)]
struct Frame<'a> {
    scale: f32,
    state: &'a UiState,
    clip: Rect,
    scroll: Option<Entity>,
    /// The nearest rounded or soft mask above.
    mask: Option<MaskShape>,
    /// From the groups above: the opacity, whether elements can be used, and whether they
    /// take the pointer at all.
    alpha: f32,
    usable: bool,
    blocks: bool,
}

impl<'a> Frame<'a> {
    fn new(scale: f32, state: &'a UiState, clip: Rect) -> Frame<'a> {
        Frame {
            scale,
            state,
            clip,
            scroll: None,
            mask: None,
            alpha: 1.0,
            usable: true,
            blocks: true,
        }
    }
}

/// `e`'s children in `rect`: one after another if `e` has a layout, by their own UI Rects
/// otherwise.
fn children(scene: &Scene, e: Entity, rect: Rect, f: &Frame, out: &mut Vec<UiItem>) {
    let kids: Vec<Entity> = scene
        .children(e)
        .into_iter()
        .filter(|&c| scene.active_in_hierarchy(c) && !scene.has::<Canvas>(c))
        .collect();
    let Some(l) = scene.get_ref::<UiLayout>(e).filter(|l| l.enabled) else {
        for c in kids {
            element(scene, c, rect, None, f, out);
        }
        return;
    };
    let pad = l.padding * f.scale;
    let gap = l.spacing * f.scale;
    let inner = rect.shrink(pad);
    let mut at = 0.0;
    for c in kids {
        let size = scene
            .get_ref::<UiRect>(c)
            .map_or(vec2(100.0, 40.0), |r| vec2(r.size.x, r.size.y))
            * f.scale;
        let (along, across, cross) = match l.direction {
            LayoutDirection::Vertical => (size.y, size.x, inner.width()),
            LayoutDirection::Horizontal => (size.x, size.y, inner.height()),
        };
        let (offset, extent) = match l.align {
            LayoutAlign::Start => (0.0, across),
            LayoutAlign::Center => ((cross - across) * 0.5, across),
            LayoutAlign::End => (cross - across, across),
            LayoutAlign::Stretch => (0.0, cross),
        };
        let placed = match l.direction {
            LayoutDirection::Vertical => Rect::from_min_size(
                pos2(inner.left() + offset, inner.top() + at),
                vec2(extent, along),
            ),
            LayoutDirection::Horizontal => Rect::from_min_size(
                pos2(inner.left() + at, inner.top() + offset),
                vec2(along, extent),
            ),
        };
        element(scene, c, rect, Some(placed), f, out);
        at += along + gap;
    }
}

fn element(
    scene: &Scene,
    e: Entity,
    parent: Rect,
    placed: Option<Rect>,
    f: &Frame,
    out: &mut Vec<UiItem>,
) {
    // Without a UI Rect, an entity groups its children in its parent's rectangle.
    let rect = placed.unwrap_or_else(|| {
        scene
            .get_ref::<UiRect>(e)
            .map_or(parent, |r| place(&r, parent, f.scale))
    });
    // A group: for it and what's under it.
    let mut g = *f;
    if let Some(group) = scene.get_ref::<UiGroup>(e).filter(|g| g.enabled) {
        if group.ignore_parent_groups {
            g.alpha = 1.0;
            g.usable = true;
            g.blocks = true;
        }
        g.alpha *= group.alpha.clamp(0.0, 1.0);
        g.usable &= group.interactable;
        g.blocks &= group.blocks_pointer;
    }
    let f = &g;
    let state = f.state;
    let color32 = |c: Rgba| color32(c, f.alpha);
    let mut push = |kind: UiKind| {
        out.push(UiItem {
            entity: e,
            rect,
            clip: f.clip,
            kind,
            scroll: f.scroll,
            scale: f.scale,
            mask: f.mask,
        });
    };
    let usable = interactable(scene, e) && f.usable && f.blocks;
    if usable || (f.blocks && scene.get_ref::<UiScroll>(e).is_some_and(|s| s.enabled)) {
        push(UiKind::Hit);
    }
    let mask = scene.get_ref::<UiMask>(e).filter(|m| m.enabled);
    if let Some(img) = scene
        .get_ref::<UiImage>(e)
        .filter(|i| i.enabled && mask.as_ref().is_none_or(|m| m.show_mask_graphic))
    {
        let mut color = img.color;
        if let Some(b) = scene.get_ref::<UiButton>(e).filter(|b| b.enabled) {
            let lit = state.hovered == Some(e) || (state.show_focus && state.focused == Some(e));
            let t = if !b.interactable {
                b.disabled_color
            } else if state.pressed == Some(e) && state.hovered == Some(e) {
                b.pressed_color
            } else if lit {
                b.hover_color
            } else {
                b.normal_color
            };
            color = color.tinted(t);
        }
        push(UiKind::Image {
            texture: img.texture.0.clone(),
            color: color32(color),
            radius: img.corner_radius.max(0.0) * f.scale,
            // A button's image always takes the pointer (unless a group says otherwise).
            blocks: (img.raycast_target || interactable(scene, e)) && f.blocks,
            look: ImageLook {
                kind: img.image_type,
                preserve_aspect: img.preserve_aspect,
                border: [
                    img.border_left,
                    img.border_right,
                    img.border_top,
                    img.border_bottom,
                ]
                .map(|b| b.max(0.0)),
                fill_center: img.fill_center,
                pixel_scale: img.pixel_scale.max(0.01) * f.scale,
                fill_method: img.fill_method,
                fill_origin: img.fill_origin,
                fill_amount: img.fill_amount.clamp(0.0, 1.0),
                clockwise: img.fill_clockwise,
            },
            fx: effects(scene, e, f.scale, f.alpha),
        });
    }
    if let Some(line) = scene
        .get_ref::<umbara_scene::components::UiLine>(e)
        .filter(|l| l.enabled)
    {
        push(UiKind::Line(Box::new(crate::ui_line::shape(
            &line, rect, f.scale, color32,
        ))));
    }
    if let Some(t) = scene.get_ref::<UiToggle>(e).filter(|t| t.enabled) {
        push(UiKind::Toggle {
            on: t.is_on,
            color: color32(t.box_color),
            check: color32(t.check_color),
        });
    }
    if let Some(s) = scene.get_ref::<UiSlider>(e).filter(|s| s.enabled) {
        let span = s.max - s.min;
        let t = if span.abs() > 1e-9 {
            ((s.value - s.min) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        push(UiKind::Slider {
            t,
            track: color32(s.track_color),
            fill: color32(s.fill_color),
            handle: color32(s.handle_color),
        });
    }
    if let Some(i) = scene.get_ref::<UiInputField>(e).filter(|i| i.enabled) {
        push(UiKind::Input {
            text: i.text.clone(),
            placeholder: i.placeholder.clone(),
            font: i.font.0.clone(),
            size: (i.font_size * f.scale).max(1.0),
            color: color32(i.text_color),
            background: color32(i.background),
            editing: state.editing == Some(e),
        });
    }
    if let Some(d) = scene.get_ref::<UiDropdown>(e).filter(|d| d.enabled) {
        let text = (d.value as usize)
            .checked_sub(1)
            .and_then(|i| d.options.get(i))
            .cloned()
            .unwrap_or_default();
        push(UiKind::Dropdown {
            text,
            font: d.font.0.clone(),
            size: (d.font_size * f.scale).max(1.0),
            color: color32(d.text_color),
            background: color32(d.background),
            open: state.open_dropdown == Some(e),
        });
    }
    if let Some(t) = scene.get_ref::<UiText>(e).filter(|t| t.enabled) {
        push(UiKind::Text {
            text: t.text.clone(),
            font: t.font.0.clone(),
            size: (t.font_size * f.scale).max(1.0),
            color: color32(t.color),
            align: t.align,
            vertical_align: t.vertical_align,
            wrap: t.wrap,
            look: Box::new(TextLook {
                rich: t.rich_text,
                style_sheet: t.style_sheet.0.clone(),
                style: t.style.clone(),
                overflow: t.overflow,
                auto_size: t
                    .auto_size
                    .then(|| (t.min_size.max(1.0) * f.scale, t.max_size.max(1.0) * f.scale)),
                character_spacing: t.character_spacing * 0.01,
                word_spacing: t.word_spacing * 0.01,
                line_spacing: t.line_spacing * 0.01,
                paragraph_spacing: t.paragraph_spacing * f.scale,
                visible: usize::try_from(t.visible_characters).ok(),
            }),
            fx: effects(scene, e, f.scale, f.alpha),
        });
    }
    if state.show_focus
        && state.focused == Some(e)
        && scene.get_ref::<UiButton>(e).is_none_or(|b| b.focus_ring)
    {
        push(UiKind::Focus);
    }
    // A scroll area: its children moved by its offset, cut to it.
    let mut inner = *f;
    let mut content = rect;
    if let Some(s) = scene.get_ref::<UiScroll>(e).filter(|s| s.enabled) {
        inner.clip = f.clip.intersect(rect);
        inner.scroll = Some(e);
        content = rect.translate(-vec2(s.offset.x, s.offset.y) * f.scale);
    }
    // A mask: its children cut to its rectangle, and to its rounded corners or soft edge.
    if let Some(m) = &mask {
        inner.clip = inner.clip.intersect(rect);
        let shape = MaskShape {
            rect,
            radius: scene
                .get_ref::<UiImage>(e)
                .filter(|i| i.enabled)
                .map_or(0.0, |i| i.corner_radius.max(0.0) * f.scale),
            softness: m.softness.max(0.0) * f.scale,
        };
        if !shape.plain() {
            inner.mask = Some(shape);
        }
    }
    children(scene, e, content, &inner, out);
}

/// The interactable element that the pointer at `point` (pixels) reaches: the topmost
/// element there that takes the pointer, or the nearest of its parents that's interactable
/// (a button's icon clicks the button). None when that is a panel, an image that blocks the
/// pointer: what's under it can't be clicked through it.
pub fn button_at(scene: &Scene, items: &[UiItem], point: Pos2) -> Option<Entity> {
    if option_at(items, point).is_some() {
        return None;
    }
    let hits = |e: Entity| {
        items
            .iter()
            .any(|i| i.entity == e && matches!(i.kind, UiKind::Hit))
    };
    let mut at = pointer_target(items, point);
    while let Some(e) = at {
        if hits(e) && interactable(scene, e) {
            return Some(e);
        }
        at = scene.parent(e);
    }
    None
}

/// The open dropdown's option at `point`: the dropdown and the option (from 0).
pub fn option_at(items: &[UiItem], point: Pos2) -> Option<(Entity, u32)> {
    items.iter().rev().find_map(|i| match i.kind {
        UiKind::DropdownOption { index, .. } if i.rect.contains(point) => Some((i.entity, index)),
        _ => None,
    })
}

/// The topmost element at `point` that takes the pointer (an image that blocks it, an
/// interactable element, a scroll area, a dropdown's list).
pub fn pointer_target(items: &[UiItem], point: Pos2) -> Option<Entity> {
    items
        .iter()
        .rev()
        .filter(|i| i.rect.contains(point) && i.shows(point))
        .find(|i| {
            matches!(
                i.kind,
                UiKind::Hit
                    | UiKind::Image { blocks: true, .. }
                    | UiKind::DropdownOption { .. }
                    | UiKind::Dropdown { .. }
            )
        })
        .map(|i| i.entity)
}

/// A slider's value at `x` (pixels) across its rectangle.
fn slider_value(s: &UiSlider, rect: Rect, x: f32) -> f32 {
    let t = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let v = s.min + (s.max - s.min) * t;
    if s.whole_numbers { v.round() } else { v }
}

/// Sets a slider's value; the event when it changed.
fn set_slider(scene: &mut Scene, e: Entity, v: f32) -> Option<UiEvent> {
    let mut s = scene.get::<UiSlider>(e)?;
    let (lo, hi) = (s.min.min(s.max), s.min.max(s.max));
    let v = v.clamp(lo, hi);
    if (v - s.value).abs() < 1e-6 {
        return None;
    }
    s.value = v;
    scene.insert(e, s);
    Some(UiEvent {
        entity: e,
        kind: UiEventKind::Value(UiValue::Number(v)),
    })
}

/// What activating `e` does (a click, Submit): a button's click, a toggle flipped, an input
/// field to type into.
fn activate(scene: &mut Scene, e: Entity, state: &mut UiState, events: &mut Vec<UiEvent>) {
    if scene
        .get::<UiButton>(e)
        .is_some_and(|b| b.enabled && b.interactable)
    {
        events.push(UiEvent {
            entity: e,
            kind: UiEventKind::Click,
        });
    }
    if let Some(mut t) = scene
        .get::<UiToggle>(e)
        .filter(|t| t.enabled && t.interactable)
    {
        t.is_on = !t.is_on;
        let on = t.is_on;
        scene.insert(e, t);
        events.push(UiEvent {
            entity: e,
            kind: UiEventKind::Value(UiValue::Bool(on)),
        });
    }
    if scene
        .get::<UiInputField>(e)
        .is_some_and(|i| i.enabled && i.interactable)
    {
        state.editing = Some(e);
    }
    if let Some(d) = scene
        .get::<UiDropdown>(e)
        .filter(|d| d.enabled && d.interactable)
    {
        if state.open_dropdown == Some(e) {
            state.open_dropdown = None;
        } else {
            state.open_dropdown = Some(e);
            state.highlight = d.value.checked_sub(1);
        }
    }
}

/// Chooses option `index` (from 0) of dropdown `e`, and closes its list.
fn choose(
    scene: &mut Scene,
    e: Entity,
    index: u32,
    state: &mut UiState,
    events: &mut Vec<UiEvent>,
) {
    state.open_dropdown = None;
    state.highlight = None;
    let Some(mut d) = scene.get::<UiDropdown>(e) else {
        return;
    };
    if (index as usize) < d.options.len() && d.value != index + 1 {
        d.value = index + 1;
        scene.insert(e, d.clone());
        events.push(UiEvent {
            entity: e,
            kind: UiEventKind::Value(UiValue::Number((index + 1) as f32)),
        });
    }
}

/// What the pointer did to elements this frame: entering and leaving them, pressing,
/// releasing and clicking them, dragging them.
fn pointer_events(
    items: &[UiItem],
    input: &UiInput,
    state: &mut UiState,
    events: &mut Vec<UiEvent>,
) {
    let p = input.pointer;
    let target = p.and_then(|p| pointer_target(items, p));
    // A click (not a drag) on a text's link: released where it was pressed.
    if !input.down
        && let (Some(at), Some(now)) = (state.press_at, p)
        && at.distance(now) <= 4.0
        && let Some((e, id)) = link_at(items, now)
    {
        events.push(UiEvent {
            entity: e,
            kind: UiEventKind::Link(id),
        });
    }
    let scale = |e: Entity| {
        items
            .iter()
            .find(|i| i.entity == e)
            .map_or(1.0, |i| i.scale.max(1e-3))
    };
    let mut send = |e: Entity, kind: PointerEvent, delta: egui::Vec2| {
        events.push(UiEvent {
            entity: e,
            kind: UiEventKind::Pointer(
                kind,
                PointerData {
                    position: p.unwrap_or_default(),
                    delta: delta / scale(e),
                },
            ),
        });
    };
    let zero = egui::Vec2::ZERO;
    if target != state.pointer_target {
        if let Some(old) = state.pointer_target {
            send(old, PointerEvent::Exit, zero);
        }
        if let Some(new) = target {
            send(new, PointerEvent::Enter, zero);
        }
        state.pointer_target = target;
    }
    let was_down = state.press_at.is_some();
    if input.down && !was_down {
        state.press_target = target;
        state.press_at = p;
        if let Some(e) = target {
            send(e, PointerEvent::Down, zero);
        }
    } else if input.down {
        if let (Some(e), Some(at), Some(now)) = (state.press_target, state.press_at, p) {
            if state.drag_target.is_none() && at.distance(now) > 4.0 {
                state.drag_target = Some(e);
                send(e, PointerEvent::BeginDrag, now - at);
            } else if state.drag_target == Some(e)
                && let Some(last) = state.last_pointer
                && last != now
            {
                send(e, PointerEvent::Drag, now - last);
            }
        }
    } else if was_down {
        if let Some(e) = state.press_target {
            send(e, PointerEvent::Up, zero);
            if state.drag_target == Some(e) {
                send(e, PointerEvent::EndDrag, zero);
            } else if target == Some(e) {
                send(e, PointerEvent::Click, zero);
            }
        }
        state.press_target = None;
        state.press_at = None;
        state.drag_target = None;
    }
    state.last_pointer = p;
}

/// The interface reacting to `input` on a `screen` (pixels): hovering, pressing, dragging
/// sliders, typing into input fields, scrolling, moving the focus with the keyboard or a
/// gamepad. Changes the elements (a toggle's state, a slider's value, a field's text) and
/// returns what happened, for their scripts.
pub fn interact(
    scene: &mut Scene,
    screen: [f32; 2],
    input: &UiInput,
    state: &mut UiState,
) -> Vec<UiEvent> {
    let items = layout(scene, screen, state);
    interact_laid(scene, screen, input, state, &items)
}

/// [`interact`], with the interface as [`layout`] laid it out on `screen` with `state`, the
/// scene unchanged since (what the last frame drew): it isn't laid out again.
pub fn interact_laid(
    scene: &mut Scene,
    screen: [f32; 2],
    input: &UiInput,
    state: &mut UiState,
    items: &[UiItem],
) -> Vec<UiEvent> {
    let mut events = Vec::new();
    // What's no longer laid out (hidden by a script, switched off, gone) keeps no focus, isn't
    // typed into and doesn't stay open: Submit (Space, Enter, a gamepad's south button) would
    // act on it, and typing would keep the game's keys.
    let shown = |e: &Entity| items.iter().any(|i| i.entity == *e);
    state.focused = state.focused.filter(shown);
    state.editing = state.editing.filter(shown);
    state.open_dropdown = state.open_dropdown.filter(shown);
    state.pressed = state.pressed.filter(shown);
    state.dragging = state.dragging.filter(shown);
    pointer_events(items, input, state, &mut events);
    let p = input.pointer;
    let hit = p.and_then(|p| button_at(scene, items, p));
    let option = p.and_then(|p| option_at(items, p));
    state.hovered = hit;
    if let Some((_, i)) = option {
        state.highlight = Some(i);
    }
    state.over_ui = p.is_some_and(|p| pointer_target(items, p).is_some());
    // A press outside an open dropdown (and its list) closes it.
    if input.down
        && !state.down
        && let Some(d) = state.open_dropdown
        && option.is_none()
        && hit != Some(d)
    {
        state.open_dropdown = None;
    }
    if input.down && !state.down {
        state.pressed_option = option.map(|o| o.1);
    } else if !input.down && state.down {
        if let (Some(i), Some((d, j))) = (state.pressed_option, option)
            && i == j
        {
            choose(scene, d, i, state, &mut events);
        }
        state.pressed_option = None;
    }
    let rect_of = |e: Entity| items.iter().find(|i| i.entity == e).map(|i| i.rect);
    // The pointer: press, drag, release.
    if input.down && !state.down {
        state.pressed = hit;
        state.show_focus = false;
        if state.editing != hit {
            state.editing = None;
        }
        // Pressed off every button: nothing keeps the focus.
        state.focused = hit;
        if let Some(e) = hit
            && let (Some(s), Some(r), Some(p)) = (scene.get::<UiSlider>(e), rect_of(e), p)
        {
            state.dragging = Some(e);
            events.extend(set_slider(scene, e, slider_value(&s, r, p.x)));
        }
    } else if input.down && state.down {
        if let (Some(e), Some(p)) = (state.dragging, p)
            && let (Some(s), Some(r)) = (scene.get::<UiSlider>(e), rect_of(e))
        {
            events.extend(set_slider(scene, e, slider_value(&s, r, p.x)));
        }
    } else if !input.down && state.down {
        if let Some(e) = state.pressed.filter(|e| Some(*e) == hit)
            && state.dragging.is_none()
        {
            activate(scene, e, state, &mut events);
        }
        state.pressed = None;
        state.dragging = None;
    }
    state.down = input.down;
    // Typing.
    if let Some(e) = state.editing {
        match scene.get::<UiInputField>(e) {
            Some(mut f) if f.enabled && f.interactable => {
                let before = f.text.clone();
                for _ in 0..input.backspace {
                    f.text.pop();
                }
                for c in input.text.chars().filter(|c| !c.is_control()) {
                    if f.max_length == 0 || (f.text.chars().count() as u32) < f.max_length {
                        f.text.push(c);
                    }
                }
                if f.text != before {
                    events.push(UiEvent {
                        entity: e,
                        kind: UiEventKind::Value(UiValue::Text(f.text.clone())),
                    });
                    scene.insert(e, f.clone());
                }
                if input.submit && !input.submit_is_space {
                    events.push(UiEvent {
                        entity: e,
                        kind: UiEventKind::Submit(f.text.clone()),
                    });
                    state.editing = None;
                }
            }
            _ => state.editing = None,
        }
        return events;
    }
    // The wheel scrolls the scroll area under the pointer.
    if input.wheel != 0.0
        && let Some(p) = p
        && let Some(e) = items
            .iter()
            .rev()
            .filter(|i| i.rect.contains(p))
            .find_map(|i| scene.has::<UiScroll>(i.entity).then_some(i.entity))
        && let Some(mut s) = scene.get::<UiScroll>(e)
        && let Some(r) = rect_of(e)
    {
        let content = items
            .iter()
            .filter(|i| i.scroll == Some(e))
            .fold(None::<Rect>, |acc, i| {
                Some(acc.map_or(i.rect, |a| a.union(i.rect)))
            });
        if let Some(c) = content {
            // The content as if unscrolled, in reference pixels.
            let px_per_ref = screen_scale(scene, e, screen);
            let shifted = vec2(s.offset.x, s.offset.y) * px_per_ref;
            let max = ((c.max.to_vec2() + shifted) - r.max.to_vec2()) / px_per_ref.max(1e-3);
            let step = input.wheel * 40.0;
            if s.vertical {
                s.offset.y = (s.offset.y - step).clamp(0.0, max.y.max(0.0));
            } else if s.horizontal {
                s.offset.x = (s.offset.x - step).clamp(0.0, max.x.max(0.0));
            }
            scene.insert(e, s);
        }
    }
    // The keyboard and gamepads: move the focus, submit.
    if let Some((_, dy)) = input.navigate
        && let Some(d) = state.open_dropdown
    {
        let n = scene
            .get::<UiDropdown>(d)
            .map_or(0, |d| d.options.len() as i32);
        let at = state.highlight.map_or(-1, |h| h as i32);
        state.highlight = Some((at + i32::from(dy)).clamp(0, (n - 1).max(0)) as u32);
        if input.submit
            && let Some(h) = state.highlight
        {
            choose(scene, d, h, state, &mut events);
        }
        return events;
    }
    if input.submit
        && let (Some(d), Some(h)) = (state.open_dropdown, state.highlight)
    {
        choose(scene, d, h, state, &mut events);
        return events;
    }
    if let Some((dx, dy)) = input.navigate {
        state.show_focus = true;
        let focused_slider = state
            .focused
            .and_then(|e| scene.get::<UiSlider>(e).map(|s| (e, s)));
        if let (Some((e, s)), true) = (focused_slider, dx != 0 && dy == 0) {
            let step = if s.whole_numbers {
                1.0
            } else {
                (s.max - s.min) / 10.0
            };
            events.extend(set_slider(scene, e, s.value + step * f32::from(dx)));
        } else {
            state.focused = next_focus(scene, items, state.focused, (dx, dy));
        }
    }
    if input.submit
        && let Some(e) = state.focused
    {
        state.show_focus = true;
        activate(scene, e, state, &mut events);
    }
    events
}

/// The interface's input from the game's (`pointer` already in pixels): the main button, the
/// wheel, typed text, Backspace, the arrows or a d-pad to move the focus, Enter, Space or a
/// gamepad's south button to submit (Space not a field being typed into).
pub fn ui_input(input: &umbara_script::Input, pointer: Option<Pos2>) -> UiInput {
    let pressed = |k: &str| {
        input.pressed.contains(k)
            || input
                .gamepads
                .iter()
                .any(|g| g.pressed.contains(&format!("dpad_{k}")))
    };
    let dx = i8::from(pressed("right")) - i8::from(pressed("left"));
    let dy = i8::from(pressed("down")) - i8::from(pressed("up"));
    let ends = input.pressed.contains("enter")
        || input.gamepads.iter().any(|g| g.pressed.contains("south"));
    let space = input.pressed.contains("space");
    UiInput {
        pointer,
        down: input.buttons[0],
        wheel: input.wheel,
        text: input.text.clone(),
        backspace: u32::from(input.pressed.contains("backspace")),
        navigate: (dx != 0 || dy != 0).then_some((dx, dy)),
        submit: ends || space,
        submit_is_space: space && !ends,
    }
}

/// Hands UI events to the elements' scripts (`on_click`, `on_value_changed`, `on_submit`).
pub fn send_events(scene: &Scene, rt: &mut umbara_script::Runtime, events: Vec<UiEvent>) {
    use umbara_script::UiArg;
    for ev in events {
        let id = scene.id(ev.entity);
        match ev.kind {
            UiEventKind::Click => rt.ui_event(id, "on_click", UiArg::None),
            UiEventKind::Value(v) => {
                let arg = match v {
                    UiValue::Bool(b) => UiArg::Bool(b),
                    UiValue::Number(n) => UiArg::Number(f64::from(n)),
                    UiValue::Text(t) => UiArg::Text(t),
                };
                rt.ui_event(id, "on_value_changed", arg);
            }
            UiEventKind::Submit(t) => rt.ui_event(id, "on_submit", UiArg::Text(t)),
            UiEventKind::Link(l) => rt.ui_event(id, "on_link", UiArg::Text(l)),
            UiEventKind::Pointer(kind, d) => rt.ui_event(
                id,
                kind.callback(),
                UiArg::Pointer {
                    x: d.position.x,
                    y: d.position.y,
                    dx: d.delta.x,
                    dy: d.delta.y,
                },
            ),
        }
    }
}

/// Tells scripts how the interface is (`UI.focused`, `UI.hovered`, `UI.pointer_over_ui`),
/// before their frame.
pub fn tell_scripts(scene: &Scene, rt: &mut umbara_script::Runtime, state: &UiState) {
    rt.set_ui_view(
        state.focused.map(|e| scene.id(e)),
        state.pointer_target.map(|e| scene.id(e)),
        state.over_ui,
    );
}

/// What scripts asked of the interface in their frame (`UI.focus`).
pub fn hear_scripts(scene: &Scene, rt: &mut umbara_script::Runtime, state: &mut UiState) {
    if let Some(f) = rt.take_focus_request() {
        state.focused = f.and_then(|id| scene.entity(id));
        state.show_focus = state.focused.is_some();
    }
}

/// What the game sees of `input` once the interface took its part: no mouse button over the
/// interface, no keys while typing into a field.
pub fn game_input(input: &umbara_script::Input, state: &UiState) -> umbara_script::Input {
    let mut out = input.clone();
    if state.over_ui || state.pressed.is_some() {
        out.buttons = [false; 3];
        for set in [&mut out.down, &mut out.pressed, &mut out.released] {
            set.retain(|k| !k.starts_with("mouse"));
        }
    }
    if state.editing.is_some() {
        out.down.retain(|k| k.starts_with("mouse"));
        out.pressed.retain(|k| k.starts_with("mouse"));
        out.released.retain(|k| k.starts_with("mouse"));
    }
    out
}

/// Pixels per reference pixel for the canvas `e` is under.
fn screen_scale(scene: &Scene, e: Entity, screen: [f32; 2]) -> f32 {
    scene
        .ancestors_and_self(e)
        .find_map(|a| scene.get::<Canvas>(a))
        .map_or(1.0, |c| c.screen_scale(screen))
}

/// The interactable element a step `dir` away from `from` (the nearest that way, favouring
/// those in line); the first one when nothing is focused.
fn next_focus(
    scene: &Scene,
    items: &[UiItem],
    from: Option<Entity>,
    (dx, dy): (i8, i8),
) -> Option<Entity> {
    let mut targets: Vec<(Entity, Rect)> = Vec::new();
    for i in items {
        if matches!(i.kind, UiKind::Hit)
            && interactable(scene, i.entity)
            && !targets.iter().any(|(e, _)| *e == i.entity)
        {
            targets.push((i.entity, i.rect));
        }
    }
    let Some(current) = from.and_then(|f| targets.iter().find(|(e, _)| *e == f)) else {
        return targets.first().map(|(e, _)| *e);
    };
    let dir = vec2(f32::from(dx), f32::from(dy)).normalized();
    let c = current.1.center();
    targets
        .iter()
        .filter(|(e, _)| *e != current.0)
        .filter_map(|(e, r)| {
            let d = r.center() - c;
            let along = d.dot(dir);
            (along > 1.0).then(|| {
                let across = (d - dir * along).length();
                (*e, along + across * 2.0)
            })
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e)
        .or(Some(current.0))
}

/// Paints `items` with `painter`: their pixels mapped to points by `origin + px * to_points`.
/// `texture` gives a texture's egui id by reference (`None`: not there, a plain colour).
/// What painting the interface needs from the game's assets: images' textures and fonts.
pub trait UiAssets {
    /// The texture of image `r`, if it's there.
    fn texture(&mut self, r: &str) -> Option<egui::TextureId>;
    /// The part of its image texture `r` shows (a sprite frame's): x, y, width, height from 0
    /// to 1.
    fn frame_rect(&mut self, _r: &str) -> [f32; 4] {
        [0.0, 0.0, 1.0, 1.0]
    }
    /// The family font `r` is drawn with (the engine's until it's loaded).
    fn font(&mut self, r: &str) -> egui::FontFamily;
    /// The size in pixels of the part of its texture image `r` shows, if known.
    fn image_size(&mut self, _r: &str) -> Option<egui::Vec2> {
        None
    }
    /// The texture of image `r` shown at `pixels` on screen: an SVG image drawn at that size
    /// (sharp at any), any other as it is.
    fn texture_for(&mut self, r: &str, _pixels: egui::Vec2) -> Option<egui::TextureId> {
        self.texture(r)
    }
    /// The text engine, when the interface's own drawing is there (none: egui's text).
    fn text_engine(&mut self) -> Option<gpu::SharedText> {
        None
    }
    /// The family font asset `r` is (none: the engine's).
    fn font_family(&mut self, _r: &str) -> Option<crate::text::Family> {
        None
    }
    /// A text style sheet by GUID.
    fn style_sheet(
        &mut self,
        _r: &str,
    ) -> Option<std::sync::Arc<umbara_scene::text::TextStyleSheet>> {
        None
    }
    /// This frame's number and a new draw's id, for the interface's own drawing.
    fn draw_id(&mut self) -> (u64, u64) {
        (0, 0)
    }
}

/// What an image is drawn as: textured polygons (points and their texture coordinates), a
/// triangle fan each, convex.
type ImagePieces = Vec<Vec<(Pos2, Pos2)>>;

/// The pieces image `look` draws over `rect` (screen points) from the texture's part `uv`
/// (its `size` in pixels, if known; `to_points` points a screen pixel).
/// A plain-colour bar's filled part (a Filled image, Horizontal or Vertical) and its corners,
/// as the whole image's rounded rectangle cuts it: the corners on its origin's side keep their
/// rounding; those on its moving edge are square until it nears the far end, where they round
/// as the image's own corners there do. None for a radial fill.
pub fn rounded_bar(
    rect: Rect,
    look: &ImageLook,
    radius: f32,
) -> Option<(Rect, egui::CornerRadius)> {
    let a = look.fill_amount.clamp(0.0, 1.0);
    let horizontal = match look.fill_method {
        UiFillMethod::Horizontal => true,
        UiFillMethod::Vertical => false,
        UiFillMethod::Radial => return None,
    };
    let from_end = matches!(
        (horizontal, look.fill_origin),
        (true, UiFillOrigin::Right) | (false, UiFillOrigin::Bottom)
    );
    let length = if horizontal {
        rect.width()
    } else {
        rect.height()
    };
    let filled = length * a;
    let r = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    // The far end's corners, rounding in over its last `r`; the origin's, at most as deep as
    // the fill.
    let edge = (r - (length - filled)).clamp(0.0, r).min(filled);
    let base = r.min(filled);
    let u = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    let (part, (nw, ne, sw, se)) = match (horizontal, from_end) {
        (true, false) => (
            Rect::from_min_size(rect.min, vec2(filled, rect.height())),
            (base, edge, base, edge),
        ),
        (true, true) => (
            Rect::from_min_max(pos2(rect.right() - filled, rect.top()), rect.max),
            (edge, base, edge, base),
        ),
        (false, false) => (
            Rect::from_min_size(rect.min, vec2(rect.width(), filled)),
            (base, base, edge, edge),
        ),
        (false, true) => (
            Rect::from_min_max(pos2(rect.left(), rect.bottom() - filled), rect.max),
            (edge, edge, base, base),
        ),
    };
    Some((
        part,
        egui::CornerRadius {
            nw: u(nw),
            ne: u(ne),
            sw: u(sw),
            se: u(se),
        },
    ))
}

pub fn image_pieces(
    rect: Rect,
    uv: Rect,
    size: Option<egui::Vec2>,
    look: &ImageLook,
    to_points: f32,
) -> ImagePieces {
    let quad = |r: Rect, t: Rect| {
        vec![
            (r.left_top(), t.left_top()),
            (r.right_top(), t.right_top()),
            (r.right_bottom(), t.right_bottom()),
            (r.left_bottom(), t.left_bottom()),
        ]
    };
    // Its proportions kept: the biggest rectangle of the texture's shape, centred.
    let fitted = |rect: Rect| match size {
        Some(s) if look.preserve_aspect && s.x > 0.0 && s.y > 0.0 => {
            let k = (rect.width() / s.x).min(rect.height() / s.y);
            Rect::from_center_size(rect.center(), s * k)
        }
        _ => rect,
    };
    // A texture pixel, in points.
    let px = look.pixel_scale * to_points;
    match (look.kind, size) {
        (UiImageType::Sliced, Some(s)) if s.x > 0.0 && s.y > 0.0 => {
            let [l, r, t, b] = look.border;
            // The borders on screen, shrunk together where the rectangle is too small.
            let kx = (rect.width() / ((l + r) * px).max(1e-6)).min(1.0);
            let ky = (rect.height() / ((t + b) * px).max(1e-6)).min(1.0);
            let xs = [
                rect.left(),
                rect.left() + l * px * kx,
                rect.right() - r * px * kx,
                rect.right(),
            ];
            let ys = [
                rect.top(),
                rect.top() + t * px * ky,
                rect.bottom() - b * px * ky,
                rect.bottom(),
            ];
            let us = [
                uv.left(),
                uv.left() + l / s.x * uv.width(),
                uv.right() - r / s.x * uv.width(),
                uv.right(),
            ];
            let vs = [
                uv.top(),
                uv.top() + t / s.y * uv.height(),
                uv.bottom() - b / s.y * uv.height(),
                uv.bottom(),
            ];
            let mut out = Vec::new();
            for j in 0..3 {
                for i in 0..3 {
                    if (i, j) == (1, 1) && !look.fill_center {
                        continue;
                    }
                    let r = Rect::from_min_max(pos2(xs[i], ys[j]), pos2(xs[i + 1], ys[j + 1]));
                    if r.width() > 0.0 && r.height() > 0.0 {
                        let t = Rect::from_min_max(pos2(us[i], vs[j]), pos2(us[i + 1], vs[j + 1]));
                        out.push(quad(r, t));
                    }
                }
            }
            out
        }
        (UiImageType::Tiled, Some(s)) if s.x > 0.0 && s.y > 0.0 => {
            let tile = (s * px).max(vec2(1.0, 1.0));
            let (nx, ny) = (
                (rect.width() / tile.x).ceil() as usize,
                (rect.height() / tile.y).ceil() as usize,
            );
            // Far too many tiles: stretched instead.
            if nx * ny > 10_000 {
                return vec![quad(rect, uv)];
            }
            let mut out = Vec::with_capacity(nx * ny);
            for j in 0..ny {
                for i in 0..nx {
                    let min = rect.min + vec2(i as f32 * tile.x, j as f32 * tile.y);
                    let max = (min + tile).min(rect.max);
                    // The last ones cut: their part of the texture.
                    let f = (max - min) / tile;
                    let t = Rect::from_min_size(uv.min, uv.size() * f);
                    out.push(quad(Rect::from_min_max(min, max), t));
                }
            }
            out
        }
        (UiImageType::Filled, _) => {
            let rect = fitted(rect);
            let a = look.fill_amount.clamp(0.0, 1.0);
            if a <= 0.0 {
                return Vec::new();
            }
            let at = |p: Pos2| {
                let f = (p - rect.min) / rect.size().max(vec2(1e-6, 1e-6));
                uv.min + uv.size() * f
            };
            match look.fill_method {
                UiFillMethod::Horizontal | UiFillMethod::Vertical => {
                    let horizontal = look.fill_method == UiFillMethod::Horizontal;
                    let from_end = matches!(
                        (horizontal, look.fill_origin),
                        (true, UiFillOrigin::Right) | (false, UiFillOrigin::Bottom)
                    );
                    let r = match (horizontal, from_end) {
                        (true, false) => {
                            Rect::from_min_size(rect.min, vec2(rect.width() * a, rect.height()))
                        }
                        (true, true) => Rect::from_min_max(
                            pos2(rect.right() - rect.width() * a, rect.top()),
                            rect.max,
                        ),
                        (false, false) => {
                            Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() * a))
                        }
                        (false, true) => Rect::from_min_max(
                            pos2(rect.left(), rect.bottom() - rect.height() * a),
                            rect.max,
                        ),
                    };
                    vec![quad(r, Rect::from_min_max(at(r.min), at(r.max)))]
                }
                UiFillMethod::Radial => {
                    let start = match look.fill_origin {
                        UiFillOrigin::Top => -std::f32::consts::FRAC_PI_2,
                        UiFillOrigin::Right => 0.0,
                        UiFillOrigin::Bottom => std::f32::consts::FRAC_PI_2,
                        UiFillOrigin::Left => std::f32::consts::PI,
                    };
                    // Screen angles grow clockwise (y is down).
                    let sweep = std::f32::consts::TAU * a * if look.clockwise { 1.0 } else { -1.0 };
                    let mut fan = vec![(rect.center(), at(rect.center()))];
                    fan.extend(
                        radial_edge(rect, start, sweep)
                            .into_iter()
                            .map(|p| (p, at(p))),
                    );
                    vec![fan]
                }
            }
        }
        _ => vec![quad(fitted(rect), uv)],
    }
}

/// The size (points) a whole texture of `size` pixels takes when image `look` covers `rect`:
/// what an SVG image is drawn at to be sharp there.
pub fn image_pixels(
    rect: Rect,
    size: Option<egui::Vec2>,
    look: &ImageLook,
    to_points: f32,
) -> egui::Vec2 {
    match (look.kind, size) {
        (UiImageType::Sliced | UiImageType::Tiled, Some(s)) => s * look.pixel_scale * to_points,
        (UiImageType::Simple | UiImageType::Filled, Some(s))
            if look.preserve_aspect && s.x > 0.0 && s.y > 0.0 =>
        {
            s * (rect.width() / s.x).min(rect.height() / s.y)
        }
        _ => rect.size(),
    }
}

/// Points on `rect`'s edge from its centre's angle `start` through `sweep` radians: the ends
/// and the corners between them (the edge is straight in between).
fn radial_edge(rect: Rect, start: f32, sweep: f32) -> Vec<Pos2> {
    let c = rect.center();
    let h = rect.size() * 0.5;
    let on_edge = |angle: f32| {
        let d = vec2(angle.cos(), angle.sin());
        let t = (h.x / d.x.abs().max(1e-6)).min(h.y / d.y.abs().max(1e-6));
        c + d * t
    };
    let corners = [
        h.y.atan2(h.x),
        h.y.atan2(-h.x),
        (-h.y).atan2(-h.x),
        (-h.y).atan2(h.x),
    ];
    // The corners' angles along the sweep (0 to 1), in order.
    let tau = std::f32::consts::TAU;
    let mut along: Vec<f32> = Vec::new();
    for turn in [-1.0f32, 0.0, 1.0, 2.0] {
        for k in corners {
            let f = (k + turn * tau - start) / sweep;
            if f > 0.0 && f < 1.0 {
                along.push(f);
            }
        }
    }
    along.sort_by(f32::total_cmp);
    along.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let mut out = vec![on_edge(start)];
    out.extend(along.into_iter().map(|f| on_edge(start + sweep * f)));
    out.push(on_edge(start + sweep));
    out
}

/// `pieces` drawn with texture `id`, tinted `color`.
fn paint_pieces(p: &egui::Painter, id: egui::TextureId, pieces: &ImagePieces, color: Color32) {
    let mut mesh = egui::Mesh::with_texture(id);
    for piece in pieces {
        let first = mesh.vertices.len() as u32;
        for &(pos, uv) in piece {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
        for k in 1..piece.len().saturating_sub(1) as u32 {
            mesh.add_triangle(first, first + k, first + k + 1);
        }
    }
    if !mesh.is_empty() {
        p.add(egui::Shape::mesh(mesh));
    }
}

/// [`UiAssets`] from an asset source, kept in `textures` for an egui context.
pub struct UiAssetsFrom<'a> {
    pub ctx: &'a egui::Context,
    pub textures: &'a mut UiTextures,
    pub src: &'a dyn umbara_assets::AssetSource,
    pub cache: &'a mut umbara_assets::AssetCache,
}

impl UiAssets for UiAssetsFrom<'_> {
    fn texture(&mut self, r: &str) -> Option<egui::TextureId> {
        // A sprite frame: its sheet's texture.
        let r = umbara_assets::material::sprite_frame(r).map_or(r, |(guid, _)| guid);
        self.textures.get(self.ctx, self.src, self.cache, r)
    }

    fn frame_rect(&mut self, r: &str) -> [f32; 4] {
        self.cache.frame_rect(self.src, r)
    }

    fn font(&mut self, r: &str) -> egui::FontFamily {
        self.textures.font(self.ctx, self.src, self.cache, r)
    }

    fn texture_for(&mut self, r: &str, pixels: egui::Vec2) -> Option<egui::TextureId> {
        match self.textures.vector(self.src, self.cache, r) {
            Some(svg) => Some(self.textures.vector_texture(self.ctx, r, &svg, pixels)),
            None => self.texture(r),
        }
    }

    fn text_engine(&mut self) -> Option<gpu::SharedText> {
        self.textures.gpu.then(|| self.textures.text.clone())
    }

    fn font_family(&mut self, r: &str) -> Option<crate::text::Family> {
        let mut e = self.textures.text.lock().ok()?;
        e.fonts.family(self.src, self.cache, r)
    }

    fn style_sheet(
        &mut self,
        r: &str,
    ) -> Option<std::sync::Arc<umbara_scene::text::TextStyleSheet>> {
        if r.is_empty() {
            return None;
        }
        let text = self.cache.text(self.src, r)?;
        if let Some((same, sheet)) = self.textures.sheets.get(r)
            && same.is(&text)
        {
            return Some(sheet.clone());
        }
        let sheet = std::sync::Arc::new(umbara_scene::text::TextStyleSheet::from_ron(&text).ok()?);
        self.textures
            .sheets
            .insert(r.to_owned(), (Same::of(&text), sheet.clone()));
        Some(sheet)
    }

    fn draw_id(&mut self) -> (u64, u64) {
        self.textures.next_draw += 1;
        (self.textures.frame, self.textures.next_draw)
    }

    fn image_size(&mut self, r: &str) -> Option<egui::Vec2> {
        if let Some(svg) = self.textures.vector(self.src, self.cache, r) {
            return Some(egui::Vec2::from(svg.size()));
        }
        let img = self.cache.image(self.src, r)?;
        let [_, _, w, h] = self.cache.frame_rect(self.src, r);
        Some(vec2(img.width as f32 * w, img.height as f32 * h))
    }
}

pub fn paint(
    items: &[UiItem],
    painter: &egui::Painter,
    origin: Pos2,
    to_points: f32,
    assets: &mut dyn UiAssets,
) {
    let map = |r: Rect| {
        Rect::from_min_max(
            origin + r.min.to_vec2() * to_points,
            origin + r.max.to_vec2() * to_points,
        )
    };
    for item in items {
        let rect = map(item.rect);
        let p = painter.with_clip_rect(map(item.clip).intersect(painter.clip_rect()));
        // A rounded or soft mask: the interface's own drawing cuts itself in its shaders,
        // what egui draws is cut once drawn (from `start`).
        let mask = item.mask.map(|m| m.to_points(&map, to_points));
        let mask_u = mask.map(|m| m.uniform(p.pixels_per_point()));
        let start = mask.map(|_| p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx().0));
        match &item.kind {
            UiKind::Image {
                texture: t,
                color,
                radius,
                look,
                fx,
                ..
            } => match (!t.is_empty())
                .then(|| {
                    let size = assets.image_size(t);
                    let pixels = image_pixels(rect, size, look, to_points) * p.pixels_per_point();
                    assets.texture_for(t, pixels).map(|id| (id, size))
                })
                .flatten()
            {
                Some((id, size)) => {
                    let [x, y, w, h] = assets.frame_rect(t);
                    let uv = Rect::from_min_size(pos2(x, y), egui::vec2(w, h));
                    let pieces = image_pieces(rect, uv, size, look, to_points);
                    // Effects behind it (shadow, glow, the blurred game), then over it.
                    if let Some(fx) = fx {
                        shape_fx(
                            &p,
                            rect,
                            *radius * to_points,
                            None,
                            fx,
                            1 | 2 | 4,
                            to_points,
                            mask_u,
                            assets,
                        );
                    }
                    match fx.as_ref().and_then(|f| f.gradient.as_ref()) {
                        Some(g) => paint_pieces_gradient(&p, id, &pieces, *color, g, rect),
                        None => paint_pieces(&p, id, &pieces, *color),
                    }
                    if let Some(fx) = fx {
                        shape_fx(
                            &p,
                            rect,
                            *radius * to_points,
                            None,
                            fx,
                            16 | 32,
                            to_points,
                            mask_u,
                            assets,
                        );
                    }
                }
                // A plain colour with effects: all of it drawn as one shape.
                None if fx.is_some() && look.kind != UiImageType::Filled => {
                    if let Some(fx) = fx {
                        let all = 1 | 2 | 4 | 8 | 16 | 32;
                        shape_fx(
                            &p,
                            rect,
                            *radius * to_points,
                            Some(*color),
                            fx,
                            all,
                            to_points,
                            mask_u,
                            assets,
                        );
                    }
                }
                // A plain colour: filled as asked (a rounded bar cut as its rectangle is),
                // otherwise (rounded) as a rectangle.
                None if look.kind == UiImageType::Filled
                    && *radius > 0.0
                    && look.fill_method != UiFillMethod::Radial =>
                {
                    if look.fill_amount > 0.0
                        && let Some((part, corners)) = rounded_bar(rect, look, *radius * to_points)
                    {
                        p.rect_filled(part, corners, *color);
                    }
                }
                None if look.kind == UiImageType::Filled => {
                    let white = Rect::from_min_max(egui::epaint::WHITE_UV, egui::epaint::WHITE_UV);
                    let pieces = image_pieces(rect, white, None, look, to_points);
                    paint_pieces(&p, egui::TextureId::default(), &pieces, *color);
                }
                None => {
                    p.rect_filled(rect, *radius * to_points, *color);
                }
            },
            UiKind::Text {
                text,
                font,
                size,
                color,
                align,
                vertical_align,
                wrap,
                look,
                fx,
            } => {
                let set = TextJob {
                    text,
                    font,
                    size: size * to_points,
                    color: *color,
                    align: *align,
                    valign: *vertical_align,
                    wrap: *wrap,
                    look,
                    fx: fx.as_deref(),
                    to_points,
                    mask: mask_u,
                };
                if paint_text(&p, rect, &set, assets, Some(item.entity)).is_none() {
                    text_in(
                        &p,
                        rect,
                        text,
                        egui::FontId::new(size * to_points, assets.font(font)),
                        *color,
                        *align,
                        *vertical_align,
                        *wrap,
                    );
                }
            }
            UiKind::Line(line) => {
                crate::ui_line::paint(&p, line, |q| origin + q.to_vec2() * to_points, to_points);
            }
            UiKind::Toggle { on, color, check } => {
                let side = rect.height().min(rect.width());
                let b = Rect::from_min_size(
                    pos2(rect.left(), rect.center().y - side * 0.5),
                    vec2(side, side),
                );
                p.rect_filled(b, side * 0.18, *color);
                if *on {
                    let w = side * 0.12;
                    let pts = [
                        b.lerp_inside(vec2(0.25, 0.52)),
                        b.lerp_inside(vec2(0.43, 0.7)),
                        b.lerp_inside(vec2(0.76, 0.3)),
                    ];
                    p.line_segment([pts[0], pts[1]], Stroke::new(w, *check));
                    p.line_segment([pts[1], pts[2]], Stroke::new(w, *check));
                }
            }
            UiKind::Slider {
                t,
                track,
                fill,
                handle,
            } => {
                let h = rect.height() * 0.25;
                let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), h));
                p.rect_filled(bar, h * 0.5, *track);
                let x = bar.left() + bar.width() * t;
                p.rect_filled(
                    Rect::from_min_max(bar.min, pos2(x, bar.bottom())),
                    h * 0.5,
                    *fill,
                );
                p.circle_filled(pos2(x, rect.center().y), rect.height() * 0.4, *handle);
            }
            UiKind::Input {
                text,
                placeholder,
                font,
                size,
                color,
                background,
                editing,
            } => {
                let size = size * to_points;
                p.rect_filled(rect, size * 0.2, *background);
                let inner = rect.shrink2(vec2(size * 0.4, 0.0));
                let shown_text = if text.is_empty() { placeholder } else { text };
                let shown_color = if text.is_empty() {
                    color.gamma_multiply(0.45)
                } else {
                    *color
                };
                let galley = p.layout_no_wrap(
                    shown_text.clone(),
                    egui::FontId::new(size, assets.font(font)),
                    shown_color,
                );
                let at = pos2(inner.left(), inner.center().y - galley.size().y * 0.5);
                let width = if text.is_empty() {
                    0.0
                } else {
                    galley.size().x
                };
                let caret_h = galley.size().y;
                p.with_clip_rect(rect.intersect(p.clip_rect()))
                    .galley(at, galley, shown_color);
                if *editing {
                    let x = at.x + width + 1.0;
                    p.line_segment(
                        [pos2(x, at.y), pos2(x, at.y + caret_h)],
                        Stroke::new((size * 0.06).max(1.0), *color),
                    );
                    p.rect_stroke(
                        rect,
                        size * 0.2,
                        Stroke::new(1.5, color.gamma_multiply(0.7)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            UiKind::Dropdown {
                text,
                font,
                size,
                color,
                background,
                open,
            } => {
                let size = size * to_points;
                p.rect_filled(rect, size * 0.2, *background);
                let inner = rect.shrink2(vec2(size * 0.4, 0.0));
                let galley = p.layout_no_wrap(
                    text.clone(),
                    egui::FontId::new(size, assets.font(font)),
                    *color,
                );
                let at = pos2(inner.left(), inner.center().y - galley.size().y * 0.5);
                p.with_clip_rect(rect.intersect(p.clip_rect()))
                    .galley(at, galley, *color);
                // The arrow: down, or up while the list is open.
                let c = pos2(inner.right() - size * 0.3, rect.center().y);
                let (w, h) = (size * 0.3, size * 0.18 * if *open { -1.0 } else { 1.0 });
                p.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(c.x - w, c.y - h),
                        pos2(c.x + w, c.y - h),
                        pos2(c.x, c.y + h),
                    ],
                    *color,
                    Stroke::NONE,
                ));
            }
            UiKind::DropdownOption {
                text,
                font,
                size,
                color,
                background,
                ..
            } => {
                let size = size * to_points;
                p.rect_filled(rect, 0.0, *background);
                let galley = p.layout_no_wrap(
                    text.clone(),
                    egui::FontId::new(size, assets.font(font)),
                    *color,
                );
                let at = pos2(
                    rect.left() + size * 0.4,
                    rect.center().y - galley.size().y * 0.5,
                );
                p.with_clip_rect(rect.intersect(p.clip_rect()))
                    .galley(at, galley, *color);
            }
            UiKind::Hit => {}
            UiKind::Focus => {
                p.rect_stroke(
                    rect.expand(2.0),
                    4.0,
                    Stroke::new(2.0, Color32::from_rgb(255, 210, 90)),
                    egui::StrokeKind::Outside,
                );
            }
        }
        if let (Some(m), Some(start)) = (mask, start) {
            mask_shapes(&p, start, &m);
        }
    }
}

/// Cuts what `p`'s layer was given from shape `start` on to `mask` (points): egui's own
/// shapes, as meshes; the interface's own drawing (callbacks) cuts itself.
fn mask_shapes(p: &egui::Painter, start: usize, mask: &MaskShape) {
    let ctx = p.ctx();
    let ppp = p.pixels_per_point();
    let options = ctx.tessellation_options(|o| *o);
    // (Without egui's prepared discs: small circles are drawn as paths.)
    let size = ctx.fonts(|f| f.font_image_size());
    let mut tess = egui::epaint::Tessellator::new(ppp, options, size, Vec::new());
    let aa = 1.0 / ppp.max(1e-3);
    let edges = mask.edges();
    ctx.graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        for i in start..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                if matches!(cs.shape, egui::Shape::Callback(_)) {
                    return;
                }
                let shape = std::mem::replace(&mut cs.shape, egui::Shape::Noop);
                let mut mesh = egui::Mesh::default();
                tess.set_clip_rect(cs.clip_rect);
                tess.tessellate_shape(shape, &mut mesh);
                cs.shape = egui::Shape::mesh(mask_mesh(&mesh, mask, &edges, aa));
            });
        }
    });
}

/// `piece` (a convex polygon of vertices) cut where `f` (affine over it) is `c`: what's
/// below, what's above; colours and texture coordinates mixed along the cut.
fn split_vertices(
    piece: &[egui::epaint::Vertex],
    f: &dyn Fn(Pos2) -> f32,
    c: f32,
) -> (Vec<egui::epaint::Vertex>, Vec<egui::epaint::Vertex>) {
    let (mut below, mut above) = (Vec::new(), Vec::new());
    for (k, &a) in piece.iter().enumerate() {
        let b = piece[(k + 1) % piece.len()];
        let (fa, fb) = (f(a.pos) - c, f(b.pos) - c);
        if fa <= 0.0 {
            below.push(a);
        }
        if fa >= 0.0 {
            above.push(a);
        }
        if (fa < 0.0 && fb > 0.0) || (fa > 0.0 && fb < 0.0) {
            let t = fa / (fa - fb);
            let mix =
                |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
            let (ca, cb) = (a.color.to_array(), b.color.to_array());
            let m = egui::epaint::Vertex {
                pos: a.pos + (b.pos - a.pos) * t,
                uv: a.uv + (b.uv - a.uv) * t,
                color: Color32::from_rgba_premultiplied(
                    mix(ca[0], cb[0]),
                    mix(ca[1], cb[1]),
                    mix(ca[2], cb[2]),
                    mix(ca[3], cb[3]),
                ),
            };
            below.push(m);
            above.push(m);
        }
    }
    (below, above)
}

/// `mesh` cut to `mask` (its `edges`; `aa` its edge's antialiasing, points): its triangles
/// inside kept, those across its edge cut along it (and along its soft edge's inner side)
/// and faded by how much of each corner it shows, those outside dropped.
fn mask_mesh(
    mesh: &egui::Mesh,
    mask: &MaskShape,
    edges: &[(egui::Vec2, f32)],
    aa: f32,
) -> egui::Mesh {
    let mut out = egui::Mesh::with_texture(mesh.texture_id);
    let inner = -(mask.softness.max(0.0) + 0.5 * aa);
    let mut add = |piece: &[egui::epaint::Vertex], fade: bool| {
        let first = out.vertices.len() as u32;
        for v in piece {
            let mut v = *v;
            if fade {
                let k = mask.coverage(v.pos, aa);
                v.color = v.color.gamma_multiply(k);
            }
            out.vertices.push(v);
        }
        for k in 1..piece.len().saturating_sub(1) as u32 {
            out.add_triangle(first, first + k, first + k + 1);
        }
    };
    for tri in mesh.indices.as_chunks::<3>().0 {
        let Some(v) = tri
            .iter()
            .map(|&i| mesh.vertices.get(i as usize).copied())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        // Wholly inside (the mask's inner side is convex): as it is.
        if v.iter().all(|x| mask.distance(x.pos) <= inner) {
            add(&v, false);
            continue;
        }
        // Each piece, and whether it's within any edge's fading band (the rest shows whole).
        let mut pieces = vec![(v, false)];
        for &(n, h) in edges {
            let f = |p: Pos2| n.x * p.x + n.y * p.y - h;
            let mut next = Vec::with_capacity(pieces.len());
            for (piece, banded) in pieces {
                let (keep, _) = split_vertices(&piece, &f, 0.5 * aa);
                if keep.len() < 3 {
                    continue;
                }
                let (a, b) = split_vertices(&keep, &f, inner);
                next.extend(
                    [(a, banded), (b, true)]
                        .into_iter()
                        .filter(|(q, _)| q.len() >= 3),
                );
            }
            pieces = next;
        }
        for (piece, banded) in &pieces {
            add(piece, *banded);
        }
    }
    out
}

/// Rich text links' places, by the text's entity: fractions of its rectangle, and their ids
/// (laid out when drawn, clicked later).
static LINKS: std::sync::Mutex<Option<HashMap<u64, Links>>> = std::sync::Mutex::new(None);

/// A text's links: their rectangles (fractions of its own) and ids.
type Links = Vec<([f32; 4], String)>;

/// The link under `p` (pixels) in a text among `items`, and the text's entity.
fn link_at(items: &[UiItem], p: Pos2) -> Option<(Entity, String)> {
    let links = LINKS.lock().ok()?;
    let links = links.as_ref()?;
    items.iter().rev().find_map(|i| {
        if !matches!(i.kind, UiKind::Text { .. }) || !i.rect.contains(p) || !i.shows(p) {
            return None;
        }
        let list = links.get(&i.entity.to_bits().get())?;
        let f = (p - i.rect.min) / i.rect.size().max(vec2(1e-3, 1e-3));
        list.iter()
            .find(|(r, _)| f.x >= r[0] && f.x <= r[0] + r[2] && f.y >= r[1] && f.y <= r[1] + r[3])
            .map(|(_, id)| (i.entity, id.clone()))
    })
}

/// A text to draw and how.
pub struct TextJob<'a> {
    pub text: &'a str,
    pub font: &'a str,
    /// Points.
    pub size: f32,
    pub color: Color32,
    pub align: TextAlign,
    pub valign: TextVAlign,
    pub wrap: bool,
    pub look: &'a TextLook,
    pub fx: Option<&'a UiFx>,
    /// Points a pixel of the item (its look's lengths are pixels).
    pub to_points: f32,
    /// The mask it's cut to, if any.
    pub mask: Option<gpu::MaskUniform>,
}

fn seconds() -> f32 {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(web_time::Instant::now)
        .elapsed()
        .as_secs_f32()
}

impl crate::text::rich::Styles for umbara_scene::text::TextStyleSheet {
    fn style(&self, name: &str) -> Option<&str> {
        umbara_scene::text::TextStyleSheet::style(self, name)
    }
}

/// Lays `job` out in `rect` (as it was laid out before, when nothing it's laid out from
/// changed) and draws it with the interface's own text drawing: its glyphs sharp at any
/// size, its effects, highlights, lines, sprites and links. None (nothing drawn) when that
/// drawing isn't there.
pub fn paint_text(
    p: &egui::Painter,
    rect: Rect,
    job: &TextJob<'_>,
    assets: &mut dyn UiAssets,
    entity: Option<Entity>,
) -> Option<std::sync::Arc<crate::text::TextLayout>> {
    use crate::text::rich::Align;
    use crate::text::{Overflow, TextSettings, VAlign};
    let engine = assets.text_engine()?;
    let look = job.look;
    let sheet = assets.style_sheet(&look.style_sheet);
    let family = match job.font {
        "" => None,
        f => assets.font_family(f),
    };
    // The fonts its tags name, found before the engine is locked.
    let mut named: HashMap<String, crate::text::Family> = HashMap::new();
    if look.rich && job.text.contains("font") {
        let styles: &dyn crate::text::rich::Styles = match &sheet {
            Some(s) => s.as_ref(),
            None => &(),
        };
        for piece in crate::text::rich::parse(job.text, true, job.size, styles, None) {
            if let crate::text::rich::Piece::Text { style, .. } = piece
                && let Some(name) = style.font
                && !named.contains_key(&name)
            {
                let guid = sheet
                    .as_ref()
                    .and_then(|s| s.font(&name))
                    .map_or(name.clone(), |f| f.0.clone());
                if let Some(f) = assets.font_family(&guid) {
                    named.insert(name, f);
                }
            }
        }
    }
    let (frame, id) = assets.draw_id();
    let mut guard = engine.lock().ok()?;
    let crate::text::TextEngine { fonts, atlas, laid } = &mut *guard;
    let family = family.unwrap_or_else(|| fonts.engine_family());
    let tp = job.to_points;
    let settings = TextSettings {
        text: job.text,
        rich: look.rich,
        size: job.size,
        color: job.color.to_srgba_unmultiplied(),
        family,
        styles: match &sheet {
            Some(s) => s.as_ref(),
            None => &(),
        },
        style: (!look.style.is_empty()).then_some(look.style.as_str()),
        align: match job.align {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
            TextAlign::Justify => Align::Justify,
        },
        valign: match job.valign {
            TextVAlign::Top => VAlign::Top,
            TextVAlign::Middle => VAlign::Middle,
            TextVAlign::Bottom => VAlign::Bottom,
        },
        wrap: job.wrap,
        overflow: match look.overflow {
            TextOverflow::Overflow => Overflow::Overflow,
            TextOverflow::Truncate => Overflow::Truncate,
            TextOverflow::Ellipsis => Overflow::Ellipsis,
        },
        auto_size: look.auto_size.map(|(a, b)| (a * tp, b * tp)),
        char_spacing: look.character_spacing,
        word_spacing: look.word_spacing,
        line_spacing: look.line_spacing,
        paragraph_spacing: look.paragraph_spacing * tp,
        visible: look.visible,
        time: seconds(),
        width: rect.width(),
        height: rect.height(),
    };
    let mut named: Vec<(String, crate::text::Family)> = named.into_iter().collect();
    named.sort_by(|a, b| a.0.cmp(&b.0));
    let kept_sheet = sheet
        .clone()
        .map(|s| s as std::sync::Arc<dyn std::any::Any + Send + Sync>);
    let laid = laid.layout(&settings, kept_sheet.as_ref(), &named, fonts);
    // A box without a width: the text runs from its anchor (left, centre or right).
    let origin = if rect.width() <= 0.5 {
        match job.align {
            TextAlign::Center => pos2(rect.center().x - laid.size[0] * 0.5, rect.top()),
            TextAlign::Right => pos2(rect.right() - laid.size[0], rect.top()),
            _ => rect.min,
        }
    } else {
        rect.min
    };
    let at = |x: f32, y: f32| origin + vec2(x, y);
    let size = crate::text::atlas::SIZE as f32;
    let mut glyphs = Vec::with_capacity(laid.glyphs.len());
    for g in &laid.glyphs {
        let Some(e) = atlas.glyph(fonts, g.face, g.glyph) else {
            continue;
        };
        let o = at(g.origin[0], g.origin[1]);
        let [l, t, r, b] = e.plane;
        let [tx, ty, tw, th] = e.texels;
        let color = g.color.map(|c| f32::from(c) / 255.0);
        glyphs.push(gpu::GlyphInstance {
            rect: [
                o.x + l * g.size,
                o.y - t * g.size,
                o.x + r * g.size,
                o.y - b * g.size,
            ],
            uv: [
                tx as f32 / size,
                ty as f32 / size,
                (tx + tw) as f32 / size,
                (ty + th) as f32 / size,
            ],
            color,
            extra: [
                o.y,
                if g.fake_bold { 1.0 } else { 0.0 },
                if g.fake_italic { 1.0 } else { 0.0 },
                0.0,
            ],
        });
    }
    drop(guard);
    // Highlights behind it.
    let to_rect = |r: &[f32; 4]| Rect::from_min_size(at(r[0], r[1]), vec2(r[2], r[3]));
    let clip = p.with_clip_rect(rect.expand(2.0).intersect(p.clip_rect()));
    let clip = if job.look.overflow == TextOverflow::Overflow {
        p.clone()
    } else {
        clip
    };
    for (r, c) in &laid.marks {
        clip.rect_filled(
            to_rect(r),
            0.0,
            Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
        );
    }
    // Its glyphs, with its effects (in ems of the field's reach).
    let reach = crate::text::atlas::RANGE / crate::text::atlas::EM * laid.font_size.max(1.0);
    let mut tfx = gpu::TextFx {
        mask: job.mask,
        ..Default::default()
    };
    if let Some(f) = job.fx {
        if let Some((c, w, _)) = f.outline {
            tfx.outline = c;
            tfx.outline_width = w * tp / reach;
        }
        if let Some((c, off, soft, _)) = f.shadow {
            tfx.shadow = c;
            tfx.shadow_offset = [off[0] * tp, off[1] * tp];
            tfx.shadow_softness = soft * tp / reach;
        }
        if let Some((c, s)) = f.glow {
            tfx.glow = c;
            tfx.glow_size = s * tp / reach;
        }
        if let Some(g) = &f.gradient {
            // Across the text's box (where it's drawn, points), or its lines' when it has
            // no width.
            let b = if rect.width() <= 0.5 {
                Rect::from_min_size(origin, vec2(laid.size[0], laid.size[1].max(1.0)))
            } else {
                rect
            };
            tfx.gradient = Some((
                g.ramp,
                [b.min.x, b.min.y, b.max.x, b.max.y],
                [g.dir[0], g.dir[1], g.kind, 0.0],
            ));
        }
    }
    if !glyphs.is_empty() {
        clip.add(egui_wgpu::Callback::new_paint_callback(
            clip.clip_rect(),
            gpu::TextDraw {
                id,
                frame,
                engine: engine.clone(),
                glyphs,
                fx: tfx,
                area: clip.clip_rect(),
            },
        ));
    }
    for (r, c) in &laid.lines {
        clip.rect_filled(
            to_rect(r),
            0.0,
            Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
        );
    }
    // Sprites: the style sheet's pictures, in their lines.
    for (r, name, c) in &laid.sprites {
        let Some(tex) = sheet.as_ref().and_then(|s| s.sprite(name)) else {
            continue;
        };
        if let Some(t) = assets.texture(&tex.0) {
            let [x, y, w, h] = assets.frame_rect(&tex.0);
            clip.image(
                t,
                to_rect(r),
                Rect::from_min_size(pos2(x, y), vec2(w, h)),
                Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
            );
        }
    }
    // Links, for clicks: fractions of the rectangle.
    if let Some(e) = entity
        && let Ok(mut links) = LINKS.lock()
    {
        let map = links.get_or_insert_with(HashMap::new);
        let key = e.to_bits().get();
        if laid.links.is_empty() {
            map.remove(&key);
        } else {
            let size = rect.size().max(vec2(1e-3, 1e-3));
            let off = origin - rect.min;
            map.insert(
                key,
                laid.links
                    .iter()
                    .map(|(r, id)| {
                        (
                            [
                                (r[0] + off.x) / size.x,
                                (r[1] + off.y) / size.y,
                                r[2] / size.x,
                                r[3] / size.y,
                            ],
                            id.clone(),
                        )
                    })
                    .collect(),
            );
        }
    }
    let animated = look.rich
        && ["<wave", "<shake", "<rainbow"]
            .iter()
            .any(|t| job.text.contains(t));
    if animated {
        p.ctx().request_repaint();
    }
    Some(laid)
}

/// An element's shape (`rect`, its corners rounded by `radius`) drawn with the effects in
/// `layers` (bits: 1 shadow, 2 glow, 4 blurred backdrop, 8 fill, 16 inner shadow, 32
/// outline); `fill`: its colour, when it's a plain colour.
#[allow(clippy::too_many_arguments)]
fn shape_fx(
    p: &egui::Painter,
    rect: Rect,
    radius: f32,
    fill: Option<Color32>,
    fx: &UiFx,
    layers: u32,
    to_points: f32,
    mask: Option<gpu::MaskUniform>,
    assets: &mut dyn UiAssets,
) {
    if assets.text_engine().is_none() {
        // Not there: at least the fill.
        if let Some(c) = fill {
            p.rect_filled(rect, radius, c);
        }
        return;
    }
    let tp = to_points;
    let c4 = |c: [f32; 4]| c;
    let mut s = gpu::ShapeInstance {
        rect: [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
        flags: [layers as f32, 1.0, 0.0, 0.0],
        ..Default::default()
    };
    s.shape[0] = radius;
    let mut reach: f32 = 2.0;
    if let Some(c) = fill {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        s.fill0 = [r, g, b, a].map(|v| f32::from(v) / 255.0);
        s.fill1 = s.fill0;
    } else {
        s.flags[0] = (layers & !8) as f32;
    }
    let mut ramps = Vec::new();
    if let Some(g) = &fx.gradient {
        s.gradient = [g.dir[0], g.dir[1], g.kind, 0.0];
        ramps.push(g.ramp);
    }
    if let Some((c, off, soft, spread)) = fx.shadow {
        s.shadow = c4(c);
        s.sizes[0] = off[0] * tp;
        s.sizes[1] = off[1] * tp;
        s.shape[2] = soft * tp;
        s.shape[3] = spread * tp;
        reach =
            reach.max(off[0].abs().max(off[1].abs()) * tp + soft * tp * 2.0 + spread.abs() * tp);
    }
    if let Some((c, w, place)) = fx.outline {
        s.outline = c4(c);
        s.shape[1] = w * tp;
        s.flags[2] = place;
        reach = reach.max(w * tp + 2.0);
    }
    if let Some((c, size)) = fx.glow {
        s.glow = c4(c);
        s.sizes[2] = size * tp;
        reach = reach.max(size * tp);
    }
    if let Some((c, size)) = fx.inner_shadow {
        s.inner = c4(c);
        s.sizes[3] = size * tp;
    }
    if let Some(b) = fx.backdrop {
        s.backdrop = [b.kind, b.radius * tp, b.saturation, b.tint[3]];
        s.tint = [b.tint[0], b.tint[1], b.tint[2], b.opacity];
        s.glass = [b.refraction * tp, b.rim * tp, b.dispersion, b.highlight];
        s.flags[3] = b.light;
    } else {
        s.flags[0] = (s.flags[0] as u32 & !4) as f32;
    }
    let q = rect.expand(reach + 2.0);
    s.quad = [q.min.x, q.min.y, q.max.x, q.max.y];
    let (frame, id) = assets.draw_id();
    let area = p.clip_rect();
    p.add(egui_wgpu::Callback::new_paint_callback(
        area,
        gpu::ShapeDraw {
            id,
            frame,
            shapes: vec![s],
            ramps,
            area,
            pixels_per_point: p.pixels_per_point(),
            mask,
        },
    ));
}

/// `piece` (a convex polygon) cut where `f` (affine over it) is `c`: what's below, what's
/// above.
type Piece = Vec<(Pos2, Pos2)>;

fn split(piece: &[(Pos2, Pos2)], f: &dyn Fn(Pos2) -> f32, c: f32) -> (Piece, Piece) {
    let (mut below, mut above) = (Vec::new(), Vec::new());
    for (k, &a) in piece.iter().enumerate() {
        let b = piece[(k + 1) % piece.len()];
        let (fa, fb) = (f(a.0) - c, f(b.0) - c);
        if fa <= 0.0 {
            below.push(a);
        }
        if fa >= 0.0 {
            above.push(a);
        }
        if (fa < 0.0 && fb > 0.0) || (fa > 0.0 && fb < 0.0) {
            let t = fa / (fa - fb);
            let m = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            below.push(m);
            above.push(m);
        }
    }
    (below, above)
}

/// `pieces` cut so a gradient's colours mixed between their corners are its own: along a
/// linear one at each of its ramp's steps that matter, a radial one in a grid.
fn gradient_pieces(pieces: &ImagePieces, g: &GradientFx, rect: Rect) -> ImagePieces {
    let mut out: Vec<Piece> = pieces.to_vec();
    let mut cut = |f: &dyn Fn(Pos2) -> f32, at: &[f32]| {
        for &c in at {
            out = out
                .iter()
                .flat_map(|p| {
                    let (a, b) = split(p, f, c);
                    [a, b]
                })
                .filter(|p| p.len() >= 3)
                .collect();
        }
    };
    if g.kind > 1.5 {
        let steps: Vec<f32> = (1..16).map(|i| i as f32 / 16.0).collect();
        let w = rect.width().max(1.0);
        let h = rect.height().max(1.0);
        cut(&|p: Pos2| (p.x - rect.left()) / w, &steps);
        cut(&|p: Pos2| (p.y - rect.top()) / h, &steps);
    } else {
        // Where the ramp bends (its colour no longer a straight line), at most 32 cuts.
        let mut at = Vec::new();
        let mut last = 0usize;
        for i in 1..RAMP - 1 {
            let bends = (0..4).any(|c| {
                let (a, b, n) = (
                    i32::from(g.ramp[last][c]),
                    i32::from(g.ramp[i][c]),
                    i32::from(g.ramp[i + 1][c]),
                );
                let span = (i + 1 - last) as i32;
                // The straight line from `last` through `i + 1`, at `i`.
                let line = a + (n - a) * (i - last) as i32 / span;
                (b - line).abs() > 2
            });
            if bends {
                at.push((i as f32 + 0.5) / RAMP as f32);
                last = i;
            }
        }
        at.truncate(32);
        let d = g.dir;
        let norm = (d[0].abs() + d[1].abs()).max(1e-3);
        let size = rect.size().max(vec2(1.0, 1.0));
        let min = rect.min;
        cut(
            &move |p: Pos2| {
                let f = (p - min) / size;
                ((f.x - 0.5) * d[0] + (f.y - 0.5) * d[1]) / norm + 0.5
            },
            &at,
        );
    }
    out
}

/// `pieces` drawn with texture `id`, tinted `color` times a gradient's.
fn paint_pieces_gradient(
    p: &egui::Painter,
    id: egui::TextureId,
    pieces: &ImagePieces,
    color: Color32,
    g: &GradientFx,
    rect: Rect,
) {
    let [r, gr, b, a] = color.to_srgba_unmultiplied();
    let base = [r, gr, b, a].map(|v| f32::from(v) / 255.0);
    let at = |pos: Pos2| {
        let c = g.color(g.at(pos, rect));
        let v: [u8; 4] = std::array::from_fn(|i| (base[i] * c[i] * 255.0).round() as u8);
        Color32::from_rgba_unmultiplied(v[0], v[1], v[2], v[3])
    };
    let pieces = gradient_pieces(pieces, g, rect);
    let mut mesh = egui::Mesh::with_texture(id);
    for piece in &pieces {
        let first = mesh.vertices.len() as u32;
        for &(pos, uv) in piece {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: at(pos),
            });
        }
        for k in 1..piece.len().saturating_sub(1) as u32 {
            mesh.add_triangle(first, first + k, first + k + 1);
        }
    }
    if !mesh.is_empty() {
        p.add(egui::Shape::mesh(mesh));
    }
}

#[allow(clippy::too_many_arguments)]
fn text_in(
    p: &egui::Painter,
    rect: Rect,
    text: &str,
    font: egui::FontId,
    color: Color32,
    align: TextAlign,
    vertical_align: TextVAlign,
    wrap: bool,
) {
    let width = if wrap { rect.width() } else { f32::INFINITY };
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
    let (halign, x) = match align {
        TextAlign::Left | TextAlign::Justify => (egui::Align::LEFT, rect.left()),
        TextAlign::Center => (egui::Align::Center, rect.center().x),
        TextAlign::Right => (egui::Align::RIGHT, rect.right()),
    };
    job.halign = halign;
    let galley = p.layout_job(job);
    let h = galley.size().y;
    let y = match vertical_align {
        TextVAlign::Top => rect.top(),
        TextVAlign::Middle => rect.center().y - h * 0.5,
        TextVAlign::Bottom => rect.bottom() - h,
    };
    p.with_clip_rect(rect.expand(2.0).intersect(p.clip_rect()))
        .galley(pos2(x, y), galley, color);
}

/// The game's interface painted onto a wgpu texture with egui (its shapes and text layout):
/// the player's screen, screenshots.
pub struct UiPainter {
    ctx: egui::Context,
    renderer: egui_wgpu::Renderer,
    textures: crate::ui::UiTextures,
}

impl UiPainter {
    pub fn new(
        device: &umbara_render::wgpu::Device,
        format: umbara_render::wgpu::TextureFormat,
    ) -> UiPainter {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::ui::fonts());
        let mut renderer = egui_wgpu::Renderer::new(device, format, Default::default());
        gpu::install(&mut renderer, device, format);
        let textures = crate::ui::UiTextures {
            gpu: true,
            ..Default::default()
        };
        UiPainter {
            ctx,
            renderer,
            textures,
        }
    }

    /// Paints `items` onto `out` (`size` pixels), over what it holds; `backdrop`: the game's
    /// picture behind it (what panels blur).
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        device: &umbara_render::wgpu::Device,
        queue: &umbara_render::wgpu::Queue,
        out: &umbara_render::wgpu::TextureView,
        size: [u32; 2],
        items: &[UiItem],
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        backdrop: Option<&umbara_render::wgpu::Texture>,
    ) {
        self.textures.begin_frame();
        gpu::set_backdrop(
            &mut self.renderer,
            backdrop.map(|t| gpu::Backdrop {
                texture: t.clone(),
                area: egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0] as f32, size[1] as f32),
                ),
                frame: self.textures.frame,
            }),
        );
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        // A font asked for the first time reaches egui between frames: laid out again then,
        // so the text is in its own font from the first picture (a screenshot's only one).
        let mut output = None;
        for _ in 0..2 {
            let fonts = self.textures.fonts_added;
            let textures = &mut self.textures;
            let mut out = self.ctx.run_ui(input.clone(), |ui| {
                let ctx = ui.ctx().clone();
                let painter = ctx.layer_painter(egui::LayerId::background());
                let mut assets = UiAssetsFrom {
                    ctx: &ctx,
                    textures,
                    src,
                    cache,
                };
                crate::ui::paint(items, &painter, egui::Pos2::ZERO, 1.0, &mut assets);
            });
            for (id, deltas) in &out.textures_delta.set {
                for delta in deltas {
                    self.renderer.update_texture(device, queue, *id, delta);
                }
            }
            for id in &out.textures_delta.free {
                self.renderer.free_texture(id);
            }
            // Applied above.
            out.textures_delta.clear();
            let again = self.textures.fonts_added != fonts;
            output = Some(out);
            if !again {
                break;
            }
        }
        let Some(output) = output else {
            return;
        };
        self.render(device, queue, out, size, output);
    }

    /// Paints what `draw` paints onto `out` (`size` pixels, one point a pixel), over what it
    /// holds: the splash, before the game.
    pub fn paint_with(
        &mut self,
        device: &umbara_render::wgpu::Device,
        queue: &umbara_render::wgpu::Queue,
        out: &umbara_render::wgpu::TextureView,
        size: [u32; 2],
        draw: impl FnOnce(&egui::Painter, egui::Rect),
    ) {
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut draw = Some(draw);
        let mut output = self.ctx.run_ui(input, |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            if let Some(draw) = draw.take() {
                draw(&painter, screen);
            }
        });
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.renderer.update_texture(device, queue, *id, delta);
            }
        }
        for id in &output.textures_delta.free {
            self.renderer.free_texture(id);
        }
        output.textures_delta.clear();
        self.render(device, queue, out, size, output);
    }

    /// Draws what egui made of a frame onto `out`.
    fn render(
        &mut self,
        device: &umbara_render::wgpu::Device,
        queue: &umbara_render::wgpu::Queue,
        out: &umbara_render::wgpu::TextureView,
        size: [u32; 2],
        output: egui::FullOutput,
    ) {
        let prims = self.ctx.tessellate(output.shapes, 1.0);
        let desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: 1.0,
        };
        let mut encoder =
            device.create_command_encoder(&umbara_render::wgpu::CommandEncoderDescriptor {
                label: Some("ui"),
            });
        let mut cmds = self
            .renderer
            .update_buffers(device, queue, &mut encoder, &prims, &desc);
        {
            let pass = encoder.begin_render_pass(&umbara_render::wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[Some(umbara_render::wgpu::RenderPassColorAttachment {
                    view: out,
                    resolve_target: None,
                    depth_slice: None,
                    ops: umbara_render::wgpu::Operations {
                        load: umbara_render::wgpu::LoadOp::Load,
                        store: umbara_render::wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), &prims, &desc);
        }
        cmds.push(encoder.finish());
        queue.submit(cmds);
    }
}

/// The fonts UI text uses everywhere (Inter, as the editor): for the player's egui.
pub fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(INTER)),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".to_owned());
    fonts
}

/// Textures for UI images and fonts for UI text, loaded into an egui context once each.
#[derive(Clone, Default)]
pub struct UiTextures {
    loaded: HashMap<
        String,
        (
            Same<umbara_assets::ImageData>,
            egui::TextureOptions,
            egui::TextureHandle,
        ),
    >,
    /// Fonts given to the context: their file (to see when it changes) and the name they
    /// were given.
    fonts: HashMap<String, (Same<Vec<u8>>, String)>,
    /// How many times a font was given to the context (it has it from the next frame).
    pub fonts_added: u64,
    /// SVG images by reference, parsed once (none: not an SVG), with the image they were
    /// imported as (to see when the file changes).
    vectors: HashMap<
        String,
        (
            Option<Same<umbara_assets::ImageData>>,
            Option<umbara_assets::svg::Svg>,
        ),
    >,
    /// SVG images drawn at a size (pixels), with when each was last used.
    drawn: HashMap<(String, [u32; 2]), (egui::TextureHandle, u64)>,
    uses: u64,
    /// The text engine (fonts and glyphs), and whether its drawing is installed where this
    /// paints (else egui's text stands in).
    pub text: gpu::SharedText,
    pub gpu: bool,
    /// Text style sheets read, by GUID.
    sheets: HashMap<
        String,
        (
            Same<String>,
            std::sync::Arc<umbara_scene::text::TextStyleSheet>,
        ),
    >,
    /// The frame being painted (each paint starts one: [`UiTextures::begin_frame`]), and
    /// the draws made in it.
    pub frame: u64,
    next_draw: u64,
}

impl UiTextures {
    /// A frame's painting starts: its draws are numbered from the first again, so a text
    /// drawn as it was keeps its number, and what the GPU made for it last frame.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.next_draw = 0;
    }
}

/// SVG drawings kept: the ones used last.
const SVG_DRAWINGS: usize = 48;

/// The engine's own font (Inter): UI text without a font, and what fonts fall back to for
/// letters they lack.
pub const INTER: &[u8] = include_bytes!("../../umbara_editor/assets/fonts/Inter-Regular.ttf");

impl UiTextures {
    /// The family font `r` (a GUID) is drawn with: its own once `ctx` has it, which is the
    /// frame after it's first asked for (egui takes fonts in between frames); the engine's
    /// until then, for no font, and for one that can't be read. Letters a font lacks come
    /// from the engine's.
    pub fn font(
        &mut self,
        ctx: &egui::Context,
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        r: &str,
    ) -> egui::FontFamily {
        let Some(mut bytes) = cache.font(src, r) else {
            return egui::FontFamily::Proportional;
        };
        // A font family (`.ufont`) draws here with its regular face.
        if umbara_scene::text::FontFamily::is_family(&bytes) {
            let regular =
                umbara_scene::text::FontFamily::from_ron(&String::from_utf8_lossy(&bytes))
                    .ok()
                    .map(|f| f.regular.0)
                    .filter(|g| !g.is_empty() && g != r);
            match regular.and_then(|g| cache.font(src, &g)) {
                Some(b) if !umbara_scene::text::FontFamily::is_family(&b) => bytes = b,
                _ => return egui::FontFamily::Proportional,
            }
        }
        // What isn't a font egui can read stays out of it (egui stops the program on one).
        if ttf_parser::Face::parse(&bytes, 0).is_err() {
            return egui::FontFamily::Proportional;
        }
        // Named by the file's version too: a changed file is a new font.
        let fresh = !self.fonts.get(r).is_some_and(|(same, _)| same.is(&bytes));
        if fresh {
            self.fonts_added += 1;
            let name = format!("ui-font:{r}:{}", self.fonts_added);
            self.fonts.insert(r.to_owned(), (Same::of(&bytes), name));
        }
        let name = self
            .fonts
            .get(r)
            .map(|(_, n)| n.clone())
            .unwrap_or_default();
        let family = egui::FontFamily::Name(name.clone().into());
        if fresh {
            use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
            ctx.add_font(FontInsert::new(
                &name,
                egui::FontData::from_owned((*bytes).clone()),
                vec![InsertFontFamily {
                    family: family.clone(),
                    priority: FontPriority::Highest,
                }],
            ));
            ctx.add_font(FontInsert::new(
                &format!("{name}:fallback"),
                egui::FontData::from_static(INTER),
                vec![InsertFontFamily {
                    family: family.clone(),
                    priority: FontPriority::Lowest,
                }],
            ));
        }
        let ready = ctx.fonts(|f| f.definitions().families.contains_key(&family));
        if ready {
            family
        } else {
            ctx.request_repaint();
            egui::FontFamily::Proportional
        }
    }

    /// The SVG image `r` is, if it's one: parsed when first asked for, and again when its
    /// file changes.
    pub fn vector(
        &mut self,
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        r: &str,
    ) -> Option<umbara_assets::svg::Svg> {
        let img = cache.image(src, r);
        if let Some((same, svg)) = self.vectors.get(r)
            && match (same, &img) {
                (Some(same), Some(img)) => same.is(img),
                (None, None) => true,
                _ => false,
            }
        {
            return svg.clone();
        }
        let svg = src
            .load_vector(r)
            .ok()
            .and_then(|bytes| umbara_assets::svg::Svg::parse(&bytes).ok());
        self.drawn.retain(|(k, _), _| k != r);
        self.vectors
            .insert(r.to_owned(), (img.as_ref().map(Same::of), svg.clone()));
        svg
    }

    /// The texture of SVG image `r` drawn at `pixels` (rounded up to fours): drawn when
    /// first wanted at that size; the drawings used last are kept.
    pub fn vector_texture(
        &mut self,
        ctx: &egui::Context,
        r: &str,
        svg: &umbara_assets::svg::Svg,
        pixels: egui::Vec2,
    ) -> egui::TextureId {
        let up = |v: f32| ((v.max(1.0) / 4.0).ceil() as u32 * 4).min(4096);
        let size = [up(pixels.x), up(pixels.y)];
        self.uses += 1;
        let key = (r.to_owned(), size);
        if let Some((h, used)) = self.drawn.get_mut(&key) {
            *used = self.uses;
            return h.id();
        }
        if self.drawn.len() >= SVG_DRAWINGS
            && let Some(oldest) = self
                .drawn
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
        {
            self.drawn.remove(&oldest);
        }
        let img = svg.draw(size[0], size[1]);
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [img.width as usize, img.height as usize],
            &img.rgba,
        );
        let h = ctx.load_texture(
            format!("ui-svg:{r}:{}x{}", size[0], size[1]),
            color,
            egui::TextureOptions::LINEAR,
        );
        let id = h.id();
        self.drawn.insert(key, (h, self.uses));
        id
    }

    /// The egui texture of the image `r` (from `cache`), loaded into `ctx` when first asked
    /// for and again when the image changes.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        src: &dyn umbara_assets::AssetSource,
        cache: &mut umbara_assets::AssetCache,
        r: &str,
    ) -> Option<egui::TextureId> {
        let (img, import) = cache.texture(src, r)?;
        let options = texture_options(&import);
        if let Some((same, was, h)) = self.loaded.get(r)
            && same.is(&img)
            && *was == options
        {
            return Some(h.id());
        }
        let same = Same::of(&img);
        let img = img.decoded();
        let size = [img.width as usize, img.height as usize];
        if img.rgba.len() != size[0] * size[1] * 4 {
            return None;
        }
        let color = egui::ColorImage::from_rgba_unmultiplied(size, &img.rgba);
        let h = ctx.load_texture(format!("ui:{r}"), color, options);
        let id = h.id();
        self.loaded.insert(r.to_owned(), (same, options, h));
        Some(id)
    }
}

/// How the interface samples an image: as its import settings say (point filtering keeps
/// pixel art's pixels sharp), clamped at its edges.
fn texture_options(import: &umbara_assets::TextureImport) -> egui::TextureOptions {
    use umbara_assets::TextureFilter;
    match import.filter {
        TextureFilter::Point => egui::TextureOptions::NEAREST,
        TextureFilter::Bilinear => egui::TextureOptions::LINEAR,
        TextureFilter::Trilinear => egui::TextureOptions {
            magnification: egui::TextureFilter::Linear,
            minification: egui::TextureFilter::Linear,
            wrap_mode: egui::TextureWrapMode::ClampToEdge,
            mipmap_mode: Some(egui::TextureFilter::Linear),
        },
    }
}

pub mod gpu;

#[cfg(test)]
mod tests;
