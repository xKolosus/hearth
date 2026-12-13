fn main() {
    #[cfg(target_os = "windows")]
    {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"))
            .join("hearth-mcp.res");
        hearth_icon::write_res(
            &out,
            &hearth_icon::Version {
                description: "Hearth — Dual-Provider MCP Coordination Server",
                product: "Hearth",
                original_filename: "hearth-mcp.exe",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
        .expect("write hearth-mcp.res");
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
