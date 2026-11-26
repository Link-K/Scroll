use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=scroll.rc");
    println!("cargo:rerun-if-changed=../../assets/scroll.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION_MAJOR");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION_MINOR");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION_PATCH");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env::var("CARGO_PKG_VERSION").expect("Cargo did not set the package version");
        let major =
            env::var("CARGO_PKG_VERSION_MAJOR").expect("Cargo did not set the major version");
        let minor =
            env::var("CARGO_PKG_VERSION_MINOR").expect("Cargo did not set the minor version");
        let patch =
            env::var("CARGO_PKG_VERSION_PATCH").expect("Cargo did not set the patch version");
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR"));
        let header = format!(
            "#define SCROLL_VERSION_MAJOR {major}\n\
             #define SCROLL_VERSION_MINOR {minor}\n\
             #define SCROLL_VERSION_PATCH {patch}\n\
             #define SCROLL_VERSION_STRING \"{version}\"\n"
        );
        fs::write(out_dir.join("scroll_version.h"), header)
            .expect("failed to write the Scroll version header");

        embed_resource::compile("scroll.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed the Scroll Windows resources");
    }
}
