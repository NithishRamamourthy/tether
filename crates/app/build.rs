//! Embeds a manifest. With it, Windows opens no console window when Tether is started by a click.

fn main() {
    println!("cargo:rerun-if-changed=tether.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}\\tether.manifest");
    }
}
