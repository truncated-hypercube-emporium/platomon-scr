//! Carry the built programs (`dist`, or `PLATOMON_DIST`) inside the
//! installer. Without all of them it still builds (CI, a fresh checkout),
//! but says so and refuses to install.

use std::path::PathBuf;

/// Everything it installs (src/main.rs: PAYLOAD).
const FILES: [&str; 7] =
    ["platomon.scr", "platomon-config.exe", "platomond.exe", "platomon.exe", "platomon-service.exe", "IntelMSR.bin", "LpcIO.bin"];

fn main() {
    println!("cargo::rustc-check-cfg=cfg(payload)");
    println!("cargo:rerun-if-env-changed=PLATOMON_DIST");
    let dist = match std::env::var_os("PLATOMON_DIST") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../dist"),
    };
    let mut missing = Vec::new();
    for f in FILES {
        let p = dist.join(f);
        println!("cargo:rerun-if-changed={}", p.display());
        if !p.is_file() {
            missing.push(f);
        }
    }
    if missing.is_empty() {
        let dist = dist.canonicalize().unwrap_or(dist);
        println!("cargo:rustc-cfg=payload");
        println!("cargo:rustc-env=PLATOMON_DIST={}", dist.display());
    } else {
        println!("cargo:warning=platomon-setup built without its files (missing from {}: {}); build dist first", dist.display(), missing.join(", "));
    }
}
