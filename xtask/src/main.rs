//! Developer tasks that aren't part of the app itself.
//!
//! - `cargo xtask icon` renders `assets/brand/icon.svg` into the PNG sizes
//!   macOS wants and packs them into `assets/brand/AppIcon.icns` with `iconutil`.
//! - `cargo xtask bundle` builds the shipping binary and wraps it in
//!   `target/dist/sqlview.app`.
//! - `cargo xtask run [file.db | postgres://…]` builds the bundle and opens
//!   it as a real Mac app, with its icon in the Dock.
//! - `cargo xtask bench-db` writes `target/bench/bench.db`, a SQLite database
//!   with 100k users and 1M orders, for measuring large results.
//! - `cargo xtask release` builds the bundle, signs it, and packs it into
//!   `target/dist/sqlview-<version>.dmg`. It signs ad hoc unless
//!   `SQLVIEW_SIGNING_IDENTITY` names a Developer ID certificate, and
//!   notarizes only when `SQLVIEW_NOTARY_PROFILE` names a `notarytool`
//!   keychain profile. See `docs/design/releasing.md`.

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
        Some("bundle") => build_bundle(),
        Some("run") => build_bundle().and_then(|()| open_bundle(std::env::args().nth(2))),
        Some("bench-db") => build_bench_database(),
        Some("release") => build_bundle().and_then(|()| build_release()),
        _ => Err("usage: cargo xtask <icon|bundle|run|bench-db|release>".to_string()),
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
    let svg =
        std::fs::read(brand_dir.join("icon.svg")).map_err(|e| format!("reading icon.svg: {e}"))?;
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).map_err(|e| e.to_string())?;

    let iconset_dir = std::env::temp_dir().join("sqlview-AppIcon.iconset");
    std::fs::create_dir_all(&iconset_dir).map_err(|e| e.to_string())?;
    for (file_name, size) in ICONSET_ENTRIES {
        render_png(&tree, *size, &iconset_dir.join(file_name))?;
    }
    // A large PNG for the README and docs.
    render_png(&tree, 512, &brand_dir.join("icon-512.png"))?;
    // The mark on the welcome screen: 64 points, at 2x.
    let app_assets = workspace_root().join("crates/sqlview/assets/brand");
    std::fs::create_dir_all(&app_assets).map_err(|e| e.to_string())?;
    render_png(&tree, 128, &app_assets.join("mark-128.png"))?;

    let status = Command::new("iconutil")
        .args(["--convert", "icns", "--output"])
        .arg(brand_dir.join("AppIcon.icns"))
        .arg(&iconset_dir)
        .status()
        .map_err(|e| format!("running iconutil: {e}"))?;
    if !status.success() {
        return Err("iconutil failed".to_string());
    }
    println!("wrote assets/brand/AppIcon.icns, icon-512.png and the app's mark-128.png");
    Ok(())
}

fn build_bundle() -> Result<(), String> {
    let root = workspace_root();
    let status = Command::new(env!("CARGO"))
        .args(["build", "--profile", "dist", "--package", "sqlview"])
        .current_dir(&root)
        .status()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !status.success() {
        return Err("building sqlview failed".to_string());
    }

    let app = root.join("target/dist/sqlview.app");
    let contents = app.join("Contents");
    if app.exists() {
        std::fs::remove_dir_all(&app).map_err(|e| format!("removing old bundle: {e}"))?;
    }
    for dir in ["MacOS", "Resources"] {
        std::fs::create_dir_all(contents.join(dir)).map_err(|e| e.to_string())?;
    }
    copy(
        &root.join("target/dist/sqlview"),
        &contents.join("MacOS/sqlview"),
    )?;
    copy(
        &root.join("assets/brand/AppIcon.icns"),
        &contents.join("Resources/AppIcon.icns"),
    )?;
    std::fs::write(contents.join("Info.plist"), info_plist()).map_err(|e| e.to_string())?;

    println!("wrote target/dist/sqlview.app");
    Ok(())
}

/// Signs the bundle, packs it into a disk image and, given a notary profile,
/// notarizes and staples it.
fn build_release() -> Result<(), String> {
    let root = workspace_root();
    let app = root.join("target/dist/sqlview.app");
    let dmg = root.join(format!(
        "target/dist/sqlview-{}.dmg",
        env!("CARGO_PKG_VERSION")
    ));

    // A Developer ID signature (with a timestamp, as notarization needs), or
    // an ad hoc one that only this Mac trusts.
    let identity = std::env::var("SQLVIEW_SIGNING_IDENTITY").unwrap_or_else(|_| "-".to_string());
    let timestamp = if identity == "-" {
        "--timestamp=none"
    } else {
        "--timestamp"
    };
    run(Command::new("codesign")
        .args([
            "--force",
            "--options",
            "runtime",
            timestamp,
            "--sign",
            &identity,
        ])
        .arg(&app))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--verbose=2"])
        .arg(&app))?;

    // The disk image holds the app and a shortcut to Applications to drag it onto.
    let staging = root.join("target/dist/dmg");
    if staging.exists() {
        std::fs::remove_dir_all(&staging)
            .map_err(|e| format!("clearing {}: {e}", staging.display()))?;
    }
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    run(Command::new("cp").arg("-R").arg(&app).arg(&staging))?;
    std::os::unix::fs::symlink("/Applications", staging.join("Applications"))
        .map_err(|e| format!("linking Applications: {e}"))?;
    run(Command::new("hdiutil")
        .args([
            "create",
            "-quiet",
            "-volname",
            "sqlview",
            "-format",
            "UDZO",
            "-ov",
            "-srcfolder",
        ])
        .arg(&staging)
        .arg(&dmg))?;
    std::fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;

    if let Ok(profile) = std::env::var("SQLVIEW_NOTARY_PROFILE") {
        run(Command::new("xcrun")
            .args([
                "notarytool",
                "submit",
                "--wait",
                "--keychain-profile",
                &profile,
            ])
            .arg(&dmg))?;
        run(Command::new("xcrun").args(["stapler", "staple"]).arg(&dmg))?;
    } else {
        println!("not notarized: set SQLVIEW_NOTARY_PROFILE to notarize");
    }
    println!("wrote {}", dmg.display());
    Ok(())
}

/// Runs a command, failing with what it was if it fails.
fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("running {command:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} failed"))
    }
}

/// Opens the built app through Launch Services, as Finder would, passing on
/// what to open.
fn open_bundle(target: Option<String>) -> Result<(), String> {
    let mut open = Command::new("open");
    open.arg(workspace_root().join("target/dist/sqlview.app"));
    if let Some(target) = target {
        open.arg("--args").arg(target);
    }
    let status = open.status().map_err(|e| format!("running open: {e}"))?;
    if !status.success() {
        return Err("open failed".to_string());
    }
    Ok(())
}

const BENCH_SCHEMA: &str = "
    PRAGMA journal_mode = OFF;
    PRAGMA synchronous = OFF;
    CREATE TABLE users (
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL, created_at TEXT NOT NULL
    );
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        user_id INTEGER NOT NULL REFERENCES users(id),
        total NUMERIC NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    BEGIN;
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 100000)
    INSERT INTO users SELECT i, 'User ' || i, 'user' || i || '@example.com',
        datetime('2024-01-01', '+' || (i % 700) || ' days') FROM n;
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 1000000)
    INSERT INTO orders SELECT i, 1 + (i * 7919) % 100000, round((i % 50000) / 100.0, 2),
        CASE i % 4 WHEN 0 THEN 'paid' WHEN 1 THEN 'shipped' WHEN 2 THEN 'pending' ELSE 'refunded' END,
        datetime('2024-01-01', '+' || (i % 700) || ' days', '+' || (i % 86400) || ' seconds') FROM n;
    COMMIT;
    CREATE INDEX orders_user_id ON orders(user_id);
";

fn build_bench_database() -> Result<(), String> {
    use sqlview_driver::{Flow, Session, SqliteConfig};

    let dir = workspace_root().join("target/bench");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("bench.db");
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("removing old bench.db: {e}"))?;
    }
    std::fs::File::create(&path).map_err(|e| e.to_string())?;

    let mut session = sqlview_sqlite::open(&SqliteConfig {
        path: path.clone(),
        read_only: false,
    })
    .map_err(|e| e.to_string())?;
    session
        .execute(BENCH_SCHEMA, &mut |_| Flow::Continue)
        .map_err(|e| format!("filling bench.db: {e}"))?;
    println!("wrote target/bench/bench.db (100k users, 1M orders)");
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))
}

fn info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>sqlview</string>
    <key>CFBundleDisplayName</key>
    <string>sqlview</string>
    <key>CFBundleIdentifier</key>
    <string>dev.sqlview.app</string>
    <key>CFBundleExecutable</key>
    <string>sqlview</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION")
    )
}

fn render_png(tree: &usvg::Tree, size: u32, path: &Path) -> Result<(), String> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or("invalid icon size")?;
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .save_png(path)
        .map_err(|e| format!("writing {}: {e}", path.display()))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}
