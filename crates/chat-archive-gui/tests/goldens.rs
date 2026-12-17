//! Golden screenshots of the demo Archive: every scene, light and dark.
//!
//! Renders with the app's own headless `--snap` and compares against
//! `tests/golden/*.png`. `RUNE_BLESS=1 cargo test -p chat-archive-gui --test
//! goldens` writes new goldens. macOS only: font smoothing differs elsewhere.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;

const SCENES: [&str; 14] = [
    "empty",
    "list",
    "created",
    "claude",
    "chatgpt",
    "gemini",
    "palette",
    "settings",
    "label-filter",
    "label-picker",
    "find",
    "semantic-offer",
    "semantic-search",
    "similar",
];
/// A pixel differs when a channel moves by more than this.
const CHANNEL_TOLERANCE: u8 = 24;
/// A scene fails when more than this share of its pixels differ.
const PIXEL_TOLERANCE: f64 = 0.002;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn snap(scene: &str, theme: &str, out: &Path) {
    let status = Command::new(env!("CARGO_BIN_EXE_chat-archive-desktop"))
        .args([
            "--snap",
            out.to_str().unwrap(),
            "--scene",
            scene,
            "--settle",
            "--size",
            "1280x820",
        ])
        .args(["--scale", "1", "--theme", theme, "--demo"])
        .env("TZ", "UTC")
        .status()
        .expect("run chat-archive-desktop");
    assert!(
        status.success(),
        "snapshot of {scene} ({theme}) failed: {status}"
    );
}

fn pixels(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).unwrap();
    buffer.truncate(info.buffer_size());
    let channels = info.color_type.samples();
    let rgba = buffer
        .chunks(channels)
        .flat_map(|px| [px[0], px[1 % channels], px[2 % channels], 255])
        .collect();
    (info.width, info.height, rgba)
}

/// The share of pixels that differ beyond the channel tolerance.
fn difference(a: &Path, b: &Path) -> f64 {
    let (wa, ha, pa) = pixels(a);
    let (wb, hb, pb) = pixels(b);
    if (wa, ha) != (wb, hb) {
        return 1.0;
    }
    let differing = pa
        .chunks(4)
        .zip(pb.chunks(4))
        .filter(|(x, y)| {
            x.iter()
                .zip(y.iter())
                .any(|(p, q)| p.abs_diff(*q) > CHANNEL_TOLERANCE)
        })
        .count();
    differing as f64 / (wa * ha) as f64
}

#[test]
fn scenes_match_their_goldens() {
    let bless = std::env::var_os("RUNE_BLESS").is_some();
    let out = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for scene in SCENES {
        for theme in ["light", "dark"] {
            let name = format!("{scene}-{theme}.png");
            let actual = out.path().join(&name);
            snap(scene, theme, &actual);
            let golden = golden_dir().join(&name);
            if bless {
                std::fs::create_dir_all(golden_dir()).unwrap();
                std::fs::copy(&actual, &golden).unwrap();
                continue;
            }
            if !golden.exists() {
                failures.push(format!("{name}: no golden (run with RUNE_BLESS=1)"));
                continue;
            }
            let share = difference(&actual, &golden);
            if share > PIXEL_TOLERANCE {
                let kept =
                    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("golden-mismatch-{name}"));
                std::fs::copy(&actual, &kept).unwrap();
                failures.push(format!(
                    "{name}: {:.2}% of pixels differ (actual at {})",
                    share * 100.0,
                    kept.display()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "golden mismatches:\n{}",
        failures.join("\n")
    );
}
