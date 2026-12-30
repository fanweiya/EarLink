use std::{env, fs, path::PathBuf};

fn color(x: f32, y: f32) -> [u8; 4] {
    let (u, v) = ((x - 32.).abs(), (y - 32.).abs());
    if (u - 17.).max(0.).hypot((v - 17.).max(0.)) > 14.5 {
        return [0; 4];
    }
    for (px, h) in [(13., 5.), (22.5, 12.), (32., 18.), (41.5, 9.), (51., 4.)] {
        if (x - px).hypot((v - h).max(0.)) < 3.1 {
            return [238, 255, 251, 255];
        }
    }
    let t = (x + y) / 128.;
    [
        (17. - 8. * t) as u8,
        (188. - 78. * t) as u8,
        (166. - 54. * t) as u8,
        255,
    ]
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let vendor = PathBuf::from("vendor/VBCABLE_Driver_Pack46.zip");
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rustc-check-cfg=cfg(bundled_cable)");
    if vendor.is_file() {
        println!("cargo:rustc-cfg=bundled_cable");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            rgba.extend(color(x as f32 + 0.5, y as f32 + 0.5))
        }
    }
    fs::write(out.join("icon.rgba"), &rgba).unwrap();
    // A single 32-bit DIB in a Windows icon directory.
    let size = 40 + 64 * 64 * 4 + 64 * 8;
    let mut ico = vec![0u8, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for n in [
        size,
        22,
        40,
        64,
        128,
        0x00200001,
        0,
        64 * 64 * 4,
        0,
        0,
        0,
        0,
    ] {
        ico.extend(u32::to_le_bytes(n));
    }
    for row in rgba.chunks_exact(256).rev() {
        for p in row.chunks_exact(4) {
            ico.extend([p[2], p[1], p[0], p[3]])
        }
    }
    ico.resize(22 + size as usize, 0);
    let path = out.join("app.ico");
    fs::write(&path, ico).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "EarLink")
        .set("FileDescription", "EarLink")
        .compile()
        .unwrap();
}
