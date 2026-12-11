//! Sets `cfg(semantic)` on the targets where Cargo.toml turns on the
//! library's `semantic` feature (those with a prebuilt ONNX Runtime).

fn main() {
    println!("cargo::rustc-check-cfg=cfg(semantic)");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let (os, arch, env) = (
        var("CARGO_CFG_TARGET_OS"),
        var("CARGO_CFG_TARGET_ARCH"),
        var("CARGO_CFG_TARGET_ENV"),
    );
    let supported = (os == "macos" && arch == "aarch64")
        || (os == "linux" && env == "gnu" && (arch == "x86_64" || arch == "aarch64"));
    if supported {
        println!("cargo::rustc-cfg=semantic");
    }
}
