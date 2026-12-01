//! Who Umbara is built on, for the About window: the work it includes (fonts, icons, rendering
//! techniques; see `ATTRIBUTION.md`) and the libraries it's made with.

/// A credit: what, by whom, under which licence.
pub struct Credit {
    pub what: &'static str,
    pub by: &'static str,
    pub licence: &'static str,
}

const fn c(what: &'static str, by: &'static str, licence: &'static str) -> Credit {
    Credit { what, by, licence }
}

/// What Umbara includes or derives from: fonts, icons, rendering techniques.
pub const INCLUDED: &[Credit] = &[
    c("CORTAO ambient occlusion", "Daniel Isheden", "MIT"),
    c("DittoSR", "Iván Serrano", "MIT"),
    c(
        "GTAO, after XeGTAO",
        "Intel Corporation; Jimenez et al.",
        "MIT",
    ),
    c(
        "SMAA",
        "Jorge Jimenez, Jose I. Echevarria, Tiago Sousa, Diego Gutierrez",
        "MIT",
    ),
    c(
        "FXAA 3.11",
        "Timothy Lottes (NVIDIA)",
        "NVIDIA FXAA licence",
    ),
    c("PBR Neutral tone mapper", "The Khronos Group", "Apache-2.0"),
    c(
        "AgX tone mapper",
        "Troy Sobotka; Benjamin Wrensch (fit)",
        "MIT",
    ),
    c("ACES fitted tone mapper", "Stephen Hill", "MIT"),
    c(
        "Inter (interface font)",
        "The Inter Project Authors",
        "SIL OFL 1.1",
    ),
    c(
        "Roboto, Open Sans, Noto Sans, IBM Plex Sans, Source Sans 3, Geist, DM Sans \
         (interface fonts to choose from)",
        "Their Project Authors; IBM Corp.; Adobe",
        "SIL OFL 1.1",
    ),
    c(
        "JetBrains Mono (code font)",
        "The JetBrains Mono Project Authors",
        "SIL OFL 1.1",
    ),
    c("Lucide icons", "Lucide Icons and Contributors", "ISC"),
];

/// The libraries Umbara is made with.
pub const LIBRARIES: &[Credit] = &[
    c(
        "egui, eframe",
        "Emil Ernerfeldt and contributors",
        "MIT OR Apache-2.0",
    ),
    c("wgpu", "The gfx-rs developers", "MIT OR Apache-2.0"),
    c("Luau", "Roblox Corporation", "MIT"),
    c("mlua", "Aleksandr Orlenko and contributors", "MIT"),
    c("Rapier", "Dimforge", "Apache-2.0"),
    c("kira", "Andrew Minnich (tesselode)", "MIT OR Apache-2.0"),
    c("Symphonia", "Philip Deljanov and contributors", "MPL-2.0"),
    c(
        "hecs",
        "Benjamin Saunders and contributors",
        "MIT OR Apache-2.0",
    ),
    c(
        "bevy_reflect, bevy_mikktspace",
        "The Bevy contributors",
        "MIT OR Apache-2.0",
    ),
    c("glam", "Cameron Hart", "MIT OR Apache-2.0"),
    c("gltf", "David Harvey-Macaulay", "MIT OR Apache-2.0"),
    c("ufbx", "Samuli Raivio (bqqbarbhg)", "MIT OR Unlicense"),
    c(
        "meshoptimizer",
        "Arseny Kapoulkine; Graham Wihlidal (Rust bindings)",
        "MIT",
    ),
    c("image", "The image-rs developers", "MIT OR Apache-2.0"),
    c("texpresso", "Jan Solanti", "MIT"),
    c(
        "zstd",
        "Meta Platforms (Zstandard); Alexandre Bury (Rust bindings)",
        "BSD 3-Clause",
    ),
    c("gilrs", "Arvamer and contributors", "MIT OR Apache-2.0"),
    c("winit", "The winit contributors", "Apache-2.0"),
    c(
        "resvg",
        "Yevhenii Reizner and contributors",
        "MIT OR Apache-2.0",
    ),
    c("rfd", "Bartłomiej Maryńczak (PolyMeilex)", "MIT"),
    c("serde, ron, toml", "Their authors", "MIT OR Apache-2.0"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything `ATTRIBUTION.md` credits is in the About window.
    #[test]
    fn the_about_window_credits_what_umbara_includes() {
        let text = include_str!("../../../ATTRIBUTION.md");
        for name in [
            "CORTAO",
            "DittoSR",
            "XeGTAO",
            "SMAA",
            "FXAA",
            "Khronos",
            "AgX",
            "ACES",
            "Inter",
            "Roboto",
            "Geist",
            "IBM Plex Sans",
            "JetBrains Mono",
            "Lucide",
        ] {
            assert!(text.contains(name), "{name} is in ATTRIBUTION.md");
            assert!(
                INCLUDED
                    .iter()
                    .any(|c| c.what.contains(name) || c.by.contains(name)),
                "{name} is credited"
            );
        }
        assert!(LIBRARIES.iter().any(|c| c.what == "kira"));
    }
}
