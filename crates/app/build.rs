//! Embeds a manifest and the icon. With the manifest, Windows opens no console window when Tether
//! is started by a click. The Start menu, Explorer and the list of apps take the icon from the
//! program.

#[path = "src/icon.rs"]
mod icon;

/// The number that the viewer's window loads it by.
const ICON: u16 = 1;
const SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=tether.manifest");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}\\tether.manifest");
        let out = std::env::var("OUT_DIR").unwrap_or_default();
        let resources = std::path::Path::new(&out).join("icon.res");
        std::fs::write(&resources, icon_resources())?;
        println!("cargo:rustc-link-arg-bins={}", resources.display());
    }
    Ok(())
}

/// The format that Microsoft's resource compiler writes and the linker reads.
fn icon_resources() -> Vec<u8> {
    const PICTURE: u16 = 3;
    const GROUP: u16 = 14;
    // The format begins with an empty entry.
    let mut out = Vec::new();
    add(&mut out, 0, 0, &[]);
    let mut group = Vec::new();
    for value in [0, 1, SIZES.len() as u16] {
        group.extend(value.to_le_bytes());
    }
    for (number, size) in (1u16..).zip(SIZES) {
        let picture = picture(size);
        // 256 is written as zero.
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((picture.len() as u32).to_le_bytes());
        group.extend(number.to_le_bytes());
        add(&mut out, PICTURE, number, &picture);
    }
    add(&mut out, GROUP, ICON, &group);
    out
}

fn add(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // The length of this header.
    for number in [kind, name] {
        out.extend([0xFF, 0xFF]); // A number follows, not a text.
        out.extend(number.to_le_bytes());
    }
    out.extend([0; 16]); // Versions, flags and language.
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// A bitmap without its file header: blue, green, red, alpha, from the bottom row up, and then a
/// mask that nothing uses since there is alpha.
fn picture(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(40u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((size * 2).to_le_bytes()); // Picture and mask.
    out.extend([1, 0, 32, 0]);
    out.extend([0; 24]);
    let pixels = icon::rgba(size);
    for row in pixels.chunks_exact(size as usize * 4).rev() {
        for pixel in row.as_chunks::<4>().0 {
            let [red, green, blue, alpha] = *pixel;
            out.extend([blue, green, red, alpha]);
        }
    }
    let mask_row = size.div_ceil(32) as usize * 4;
    out.resize(out.len() + mask_row * size as usize, 0);
    out
}
