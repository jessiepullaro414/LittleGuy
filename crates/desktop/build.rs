//! Embeds the Windows application manifest (common controls v6, per-monitor DPI v2,
//! asInvoker) and the resources in `little-guy.rc` (the icon and version info).
fn main() {
    println!("cargo:rerun-if-changed=little-guy.manifest");
    println!("cargo:rerun-if-changed=little-guy.rc");
    println!("cargo:rerun-if-changed=assets/little-guy.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let manifest = std::path::Path::new(&dir).join("little-guy.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let v = |k: &str| std::env::var(k).unwrap_or_else(|_| "0".into());
        let (major, minor, patch) = (
            v("CARGO_PKG_VERSION_MAJOR"),
            v("CARGO_PKG_VERSION_MINOR"),
            v("CARGO_PKG_VERSION_PATCH"),
        );
        let string = format!("LG_VER_STRING=\"{}\"", v("CARGO_PKG_VERSION"));
        embed_resource::compile(
            "little-guy.rc",
            [
                format!("LG_VER_MAJOR={major}"),
                format!("LG_VER_MINOR={minor}"),
                format!("LG_VER_PATCH={patch}"),
                string,
            ],
        )
        .manifest_required()
        .expect("compile little-guy.rc");
    }
}
