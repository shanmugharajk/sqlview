//! Developer tasks that aren't part of the app itself.
//!
//! `cargo xtask icon` renders `assets/brand/icon.svg` into the PNG sizes macOS
//! wants and packs them into `assets/brand/AppIcon.icns` with `iconutil`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use resvg::{tiny_skia, usvg};

/// Every size an `.iconset` folder expects: (file name, pixel size).
const ICONSET_ENTRIES: &[(&str, u32)] = &[
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
];

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let result = match task.as_deref() {
        Some("icon") => build_icon(),
        _ => Err("usage: cargo xtask icon".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn build_icon() -> Result<(), String> {
    let brand_dir = workspace_root().join("assets/brand");
    let svg = std::fs::read(brand_dir.join("icon.svg")).map_err(|e| format!("reading icon.svg: {e}"))?;
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).map_err(|e| e.to_string())?;

    let iconset_dir = std::env::temp_dir().join("sqlview-AppIcon.iconset");
    std::fs::create_dir_all(&iconset_dir).map_err(|e| e.to_string())?;
    for (file_name, size) in ICONSET_ENTRIES {
        render_png(&tree, *size, &iconset_dir.join(file_name))?;
    }
    // A large PNG for the README and docs.
    render_png(&tree, 512, &brand_dir.join("icon-512.png"))?;

    let status = Command::new("iconutil")
        .args(["--convert", "icns", "--output"])
        .arg(brand_dir.join("AppIcon.icns"))
        .arg(&iconset_dir)
        .status()
        .map_err(|e| format!("running iconutil: {e}"))?;
    if !status.success() {
        return Err("iconutil failed".to_string());
    }
    println!("wrote assets/brand/AppIcon.icns and icon-512.png");
    Ok(())
}

fn render_png(tree: &usvg::Tree, size: u32, path: &Path) -> Result<(), String> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or("invalid icon size")?;
    let scale = size as f32 / tree.size().width();
    resvg::render(tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.save_png(path).map_err(|e| format!("writing {}: {e}", path.display()))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives in the workspace").to_path_buf()
}
