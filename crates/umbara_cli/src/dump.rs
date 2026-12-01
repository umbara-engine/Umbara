//! `dump`: a scene's entities as an indented tree, each with its components (as RON, asset
//! references followed by where they are).

use umbara_scene::Scene;
use umbara_scene::registry;

use crate::args::Args;
use crate::session::{Session, open_first};

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["no-components"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, "dump <project> [scene] [--no-components]") {
        Ok(s) => s,
        Err(c) => return c,
    };
    let scene = match s
        .scene_path(args.positional.get(1).map(String::as_str))
        .and_then(|p| s.load_scene(&p))
    {
        Ok(sc) => sc,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 1;
        }
    };
    print!("{}", tree(&s, &scene, !args.flag("no-components"), None));
    0
}

/// The scene as text: an entity a line (indented under its parent), its components below it.
/// With the game's runtime (`run --dump`), how each Animator runs too.
pub fn tree(
    s: &Session,
    scene: &Scene,
    components: bool,
    runtime: Option<&umbara_script::Runtime>,
) -> String {
    let mut out = format!("{}\n", scene.name);
    for e in scene.walk() {
        let depth = scene.ancestors_and_self(e).count();
        let pad = "  ".repeat(depth);
        let mut head = format!("{pad}{} (id {})", scene.name(e), scene.id(e).0);
        if !scene.is_active(e) {
            head.push_str(" [inactive]");
        }
        let tag = scene.tag(e);
        if tag != umbara_scene::components::UNTAGGED {
            head.push_str(&format!(" [tag {tag}]"));
        }
        if scene.layer(e) != 0 {
            head.push_str(&format!(" [layer {}]", scene.layer(e)));
        }
        out.push_str(&head);
        out.push('\n');
        if !components {
            continue;
        }
        // Where it is, rotations in degrees (as the Inspector shows them).
        let t = scene.transform(e);
        let (y, x, z) = t.rotation.to_euler(glam::EulerRot::YXZ);
        let v = |v: glam::Vec3| format!("({}, {}, {})", round(v.x), round(v.y), round(v.z));
        out.push_str(&format!(
            "{pad}  · Transform(position: {}, rotation: {}, scale: {})\n",
            v(t.position),
            v(glam::Vec3::new(x, y, z).map(f32::to_degrees)),
            v(t.scale)
        ));
        for info in registry::components() {
            if info.name == "Transform" {
                continue;
            }
            let Some(c) = info.save(scene.world(), e) else {
                continue;
            };
            let text = ron::to_string(&c).unwrap_or_default();
            out.push_str(&format!("{pad}  · {}\n", named(s, &text)));
        }
        if let Some(state) = runtime.and_then(|r| r.animator_state(scene.id(e))) {
            out.push_str(&format!("{pad}  ↳ animator: {state}\n"));
        }
    }
    out
}

/// A number with at most three decimals, without trailing zeros.
fn round(v: f32) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    let r = if r == 0.0 { 0.0 } else { r };
    format!("{r}")
}

/// RON with each asset reference followed by its path: `"0a1b…" ‹Assets/Red.umat›`.
fn named(s: &Session, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('"') {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let Some(j) = rest.find('"') else {
            break;
        };
        let lit = &rest[..j];
        out.push_str(lit);
        out.push('"');
        rest = &rest[j + 1..];
        let guid = lit.split('#').next().unwrap_or(lit);
        if guid.len() == 32
            && let Some(p) = s.db.path(guid)
        {
            out.push_str(&format!(" ‹{}›", s.rel(p)));
        }
    }
    out.push_str(rest);
    out
}
