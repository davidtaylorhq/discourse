fn main() {
    // Ruby defines the extension's undefined symbols when it loads it, which Apple's linker must be told.
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup");
    }
}
