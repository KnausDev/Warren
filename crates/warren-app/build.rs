//! Puts Warren's icon into the executable, so Explorer, the taskbar and the
//! Start menu show it. Needs the Windows resource compiler, so it only runs
//! when building on Windows for Windows.

fn main() {
    println!("cargo::rerun-if-changed=assets/warren.rc");
    println!("cargo::rerun-if-changed=assets/warren.ico");
    if !cfg!(windows) || std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    if let Err(error) =
        embed_resource::compile("assets/warren.rc", embed_resource::NONE).manifest_optional()
    {
        println!("cargo::warning=no icon in the executable: {error}");
    }
}
