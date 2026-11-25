fn main() {
    println!("cargo:rerun-if-changed=scroll.rc");
    println!("cargo:rerun-if-changed=../../assets/scroll.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("scroll.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed the Scroll Windows icon");
    }
}
