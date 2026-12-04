//! Renders `assets/app-icon/umbara.svg` into the PNG (window icon) and ICO (Windows
//! executable) next to it, and `umbara-package.svg` into the ICO Windows shows on
//! `.umbarapkg` files: `cargo run -p umbara_editor --example make_icon`.

use image::{ImageFormat, RgbaImage};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/app-icon");
    let read = |name: &str| -> Result<resvg::usvg::Tree, Box<dyn std::error::Error>> {
        let svg = std::fs::read(dir.join(name))?;
        Ok(resvg::usvg::Tree::from_data(
            &svg,
            &resvg::usvg::Options::default(),
        )?)
    };
    let render =
        |tree: &resvg::usvg::Tree, size: u32| -> Result<RgbaImage, Box<dyn std::error::Error>> {
            let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("bad size")?;
            let scale = size as f32 / tree.size().width();
            resvg::render(
                tree,
                resvg::tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            // tiny-skia keeps premultiplied alpha; PNG wants it straight.
            let pixels = pixmap
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.red(), c.green(), c.blue(), c.alpha()]
                })
                .collect();
            RgbaImage::from_raw(size, size, pixels).ok_or_else(|| "bad buffer".into())
        };
    let app = read("umbara.svg")?;
    let package = read("umbara-package.svg")?;
    render(&app, 256)?.save_with_format(dir.join("umbara-256.png"), ImageFormat::Png)?;
    // The ICO encoder takes one image; 256 px is what Explorer scales down from.
    render(&app, 256)?.save_with_format(dir.join("umbara.ico"), ImageFormat::Ico)?;
    render(&package, 256)?.save_with_format(dir.join("umbara-package.ico"), ImageFormat::Ico)?;
    println!("wrote umbara-256.png, umbara.ico and umbara-package.ico");
    Ok(())
}
