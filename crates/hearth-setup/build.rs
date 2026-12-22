//! The setup program's icon and version resource, as the other Hearth programs have them.

fn main() {
    #[cfg(target_os = "windows")]
    {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("hearth-setup.res");
        hearth_icon::write_res(
            &out,
            &hearth_icon::Version {
                description: "Hearth Setup",
                product: "Hearth",
                original_filename: "hearth-setup.exe",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
        .expect("write hearth-setup.res");
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
