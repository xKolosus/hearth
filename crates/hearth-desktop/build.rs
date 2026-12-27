fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    the_pinned_hyperpane();
    #[cfg(target_os = "windows")]
    {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"))
            .join("hearth-desktop.res");
        hearth_icon::write_res(
            &out,
            &hearth_icon::Version {
                description: "Hearth",
                product: "Hearth",
                original_filename: "hearth-desktop.exe",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
        .expect("write hearth-desktop.res");
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
}

/// Hyperpane is the commit that the root `Cargo.toml` pins, unless `.cargo/hyperpane-local.toml` puts somebody's own copy in
/// its place. That is told in a line, and ends a build that is to be given to people (`HEARTH_RELEASE=1`).
fn the_pinned_hyperpane() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.cargo");
    // The folder and not the file: cargo runs this again at every build when a file it is to watch is not there.
    println!("cargo:rerun-if-changed={}", folder.display());
    println!("cargo:rerun-if-env-changed=HEARTH_RELEASE");
    if !folder.join("hyperpane-local.toml").exists() {
        return;
    }
    let own = "Hyperpane comes from .cargo/hyperpane-local.toml, not from the commit Hearth was tested with";
    assert!(std::env::var_os("HEARTH_RELEASE").is_none(), "{own}: remove that file to build a release");
    println!("cargo:warning={own}");
}
