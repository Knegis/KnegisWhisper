fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/managed_peer/darwin.c");
        cc::Build::new()
            .file("src/managed_peer/darwin.c")
            .compile("kw_engine_peer");
        println!("cargo:rustc-link-lib=proc");
    }
}
