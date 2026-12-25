fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    the_right_hyperpane();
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

/// Hyperpane is the checkout beside this one, whatever it is at. `hyperpane.rev` names the commit Hearth was tested with:
/// another one is told in a line, and ends a build that is to be given to people (`HEARTH_RELEASE=1`).
fn the_right_hyperpane() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let (rev, beside) = (here.join("../../hyperpane.rev"), here.join("../../../hyperpane"));
    println!("cargo:rerun-if-changed={}", rev.display());
    println!("cargo:rerun-if-env-changed=HEARTH_RELEASE");
    let wanted = std::fs::read_to_string(&rev).unwrap_or_default().trim().to_string();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&beside).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    // A copy without its history says nothing of what it is; a folder inside another repository is such a copy too.
    let is_checkout = git(&["rev-parse", "--show-prefix"]).is_some_and(|p| p.is_empty());
    let found = git(&["rev-parse", "HEAD"]).filter(|_| is_checkout);
    if let Some(log) = git(&["rev-parse", "--path-format=absolute", "--git-path", "logs/HEAD"]).filter(|_| is_checkout) {
        if std::path::Path::new(&log).exists() {
            println!("cargo:rerun-if-changed={log}");
        }
    }
    let changed = is_checkout && git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let wrong = match found {
        Some(at) if at != wanted => format!("Hyperpane beside this repository is at {at}, Hearth was tested with {wanted}"),
        Some(_) if changed => format!("Hyperpane beside this repository has changes on top of {wanted}, which Hearth was tested with"),
        Some(_) => return,
        None => format!("which Hyperpane lies beside this repository is not known; Hearth was tested with {wanted}"),
    };
    assert!(std::env::var_os("HEARTH_RELEASE").is_none(), "{wrong}");
    println!("cargo:warning={wrong}");
}
