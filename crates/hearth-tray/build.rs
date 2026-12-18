//! Renders the Hearth emblem once, at build time: raw RGBA at each size the notification area asks for (so the
//! running tray only paints its small badge), and on Windows the exe's icon and version resource.

/// The notification area's small icon from 100% to 300% display scale. Keep in step with `icon_art::EMBLEMS`.
const TRAY_SIZES: [u32; 6] = [16, 20, 24, 32, 40, 48];

fn main() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    for size in TRAY_SIZES {
        std::fs::write(out.join(format!("emblem-{size}.rgba")), hearth_icon::raster(size)).expect("write emblem");
    }
    #[cfg(target_os = "windows")]
    {
        let res = out.join("hearth-tray.res");
        hearth_icon::write_res(
            &res,
            &hearth_icon::Version {
                description: "Hearth — notification-area tray",
                product: "Hearth",
                original_filename: "hearth-tray.exe",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
        .expect("write hearth-tray.res");
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
