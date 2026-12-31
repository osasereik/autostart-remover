// Embeds the application icon and manifest into the .exe.
// The icon is drawn by src/icon.rs, so this writes an .ico from the same code and
// compiles it with windres (part of MinGW). If windres is missing the build still
// succeeds, just without an embedded icon.

use std::path::Path;
use std::process::Command;

include!("src/icon.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::env::var("OUT_DIR").unwrap();
    let ico = Path::new(&out).join("app.ico");
    std::fs::write(&ico, build_ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();

    let manifest = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("app.manifest");
    let rc = Path::new(&out).join("app.rc");
    let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{}\"\n1 24 \"{}\"\n", esc(&ico), esc(&manifest))).unwrap();

    let obj = Path::new(&out).join("app_res.o");
    let status = Command::new("windres")
        .arg("--input").arg(&rc)
        .arg("--output").arg(&obj)
        .arg("--output-format=coff")
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", obj.display()),
        Ok(s) => println!("cargo:warning=windres failed ({s}); building without an embedded icon"),
        Err(e) => println!("cargo:warning=windres not found ({e}); building without an embedded icon. Run build.ps1 so MinGW is on PATH."),
    }
}

/// A multi-size .ico using classic 32-bit bitmap entries.
fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = sizes.iter().map(|&s| (s, ico_bitmap(s))).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, data) in &images {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &images {
        out.extend_from_slice(data);
    }
    out
}

fn ico_bitmap(size: u32) -> Vec<u8> {
    let px = rgba(size);
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // colour + mask rows
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]); // no compression, sizes and palettes unused
    // Pixel rows are stored bottom-up as BGRA.
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
        }
    }
    // 1-bit AND mask, rows padded to 32 bits. All zero: alpha does the work.
    let row = ((size + 31) / 32 * 4) as usize;
    out.extend(std::iter::repeat(0u8).take(row * size as usize));
    out
}
