//! Generates the Command Palette interfaces from Microsoft's metadata, on
//! Windows only; elsewhere the extension is not built.

use std::{env, path::Path};

const METADATA: &str = "metadata/Microsoft.CommandPalette.Extensions.winmd";

fn main() {
    println!("cargo::rerun-if-changed={METADATA}");
    if env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let out = env::var("OUT_DIR").unwrap_or_default();
    let out = Path::new(&out).join("bindings.rs");
    let out = out.to_string_lossy();
    // It stops the build by itself if anything is wrong.
    let _ = windows_bindgen::bindgen([
        "--in",
        METADATA,
        "default",
        "--out",
        &*out,
        "--filter",
        "Microsoft.CommandPalette.Extensions",
        "--reference",
        "windows,skip-root,Windows",
        "--flat",
        "--implement",
        "--no-allow",
    ]);
}
