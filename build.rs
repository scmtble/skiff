fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SKIFF_VERSION");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let rc = std::path::Path::new("assets/app-icon.rc");
        let ico = std::path::Path::new("assets/app-icon.ico");
        println!("cargo:rerun-if-changed={}", rc.display());
        println!("cargo:rerun-if-changed={}", ico.display());
        embed_resource::compile(rc, embed_resource::ParamsIncludeDirs(["assets"]))
            .manifest_required()
            .unwrap();
    }
}
