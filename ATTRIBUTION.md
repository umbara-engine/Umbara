# Attribution

Every asset bundled with Umbara, its author, source and licence.

| Files | What | Author | Source | Licence |
|---|---|---|---|---|
| `crates/umbara_editor/assets/fonts/Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf` | Inter 4.001 (UI font) | The Inter Project Authors (Rasmus Andersson) | <https://github.com/rsms/inter> | SIL OFL 1.1, [`OFL-Inter.txt`](crates/umbara_editor/assets/fonts/OFL-Inter.txt) |
| `crates/umbara_editor/assets/fonts/Roboto.ttf`, `OpenSans.ttf`, `NotoSans.ttf`, `IBMPlexSans.ttf`, `SourceSans3.ttf`, `Geist.ttf`, `DMSans.ttf` | Roboto, Open Sans, Noto Sans, IBM Plex Sans, Source Sans 3, Geist and DM Sans, variable (interface fonts to choose from in Preferences) | The Roboto, Open Sans, Noto, Geist and DM Sans Project Authors; IBM Corp.; Adobe | <https://github.com/google/fonts> (`ofl/`) | SIL OFL 1.1, `OFL-<Font>.txt` next to each |
| `crates/umbara_editor/assets/fonts/JetBrainsMono-Regular.ttf` | JetBrains Mono 2.305 (code) | The JetBrains Mono Project Authors | <https://github.com/JetBrains/JetBrainsMono> | SIL OFL 1.1, [`OFL-JetBrainsMono.txt`](crates/umbara_editor/assets/fonts/OFL-JetBrainsMono.txt) |
| `crates/umbara_editor/assets/icons/*.svg` | Lucide icons, some as Lucide draws them and the rest written out in its 24 px stroke style | Lucide Icons and Contributors | <https://github.com/lucide-icons/lucide> | ISC, [`LICENSE-lucide.txt`](crates/umbara_editor/assets/icons/LICENSE-lucide.txt) |
| `crates/umbara_editor/assets/app-icon/umbara.svg` and the PNG/ICO rendered from it | The app icon | Umbara | this repository | MIT |

## Rendering code derived from others

| Files | What | Author | Source | Licence |
|---|---|---|---|---|
| `crates/umbara_render/src/shaders/dittosr.wgsl`, `src/dittosr.rs` | DittoSR 0.7.0, the temporal upscaler, derived from Snapdragon Game Super Resolution 2 | Qualcomm Innovation Center (GSR 2); Iván Serrano (DittoSR) | <https://github.com/quic/snapdragon-gsr> | BSD 3-Clause, [`LICENSE-snapdragon-gsr.txt`](crates/umbara_render/src/shaders/LICENSE-snapdragon-gsr.txt) |
| `crates/umbara_render/src/shaders/ao.wgsl` (CORTAO passes), `shaders/cortao/24x24x16x16_R16_UINT.bin` | CORTAO ambient occlusion and its occluder lookup table | Daniel Isheden | CORTAO | MIT, [`LICENSE-CORTAO`](crates/umbara_render/src/shaders/cortao/LICENSE-CORTAO) |
| `crates/umbara_render/src/shaders/ao.wgsl` (GTAO passes) | Ground-truth ambient occlusion, after XeGTAO | Intel Corporation (XeGTAO); Jimenez et al. (the technique) | <https://github.com/GameTechDev/XeGTAO> | MIT |
| `crates/umbara_render/src/shaders/smaa.wgsl`, `src/smaa.rs` | SMAA 1x, its area and search textures generated as AreaTex.py and SearchTex.py do | Jorge Jimenez, Jose I. Echevarria, Tiago Sousa, Diego Gutierrez | <https://github.com/iryoku/smaa> | MIT |
| `crates/umbara_render/src/shaders/fxaa.wgsl` | FXAA, after FXAA 3.11's quality preset | Timothy Lottes (NVIDIA) | FXAA 3.11 | NVIDIA's permissive FXAA licence |
| `crates/umbara_render/src/shaders/composite.wgsl` | Khronos PBR Neutral tone mapper | The Khronos Group | <https://github.com/KhronosGroup/ToneMapping> | Apache-2.0 |
| `crates/umbara_render/src/shaders/composite.wgsl` | AgX tone mapper (minimal polynomial fit) | Troy Sobotka (AgX); Benjamin Wrensch (the fit) | <https://iolite-engine.com/blog_posts/minimal_agx_implementation> | MIT |
| `crates/umbara_render/src/shaders/composite.wgsl` | ACES fitted tone mapper | Stephen Hill (the fit) | <https://github.com/TheRealMJP/BakingLab> | MIT |
