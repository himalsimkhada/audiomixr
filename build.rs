//! Gives audiomixr.exe its icon and name.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon_with_id("assets/icon.ico", "1") // the startup shortcut uses this number
            .set("ProductName", "AudioMixr")
            .set("FileDescription", "AudioMixr")
            .compile()
            .expect("couldn't add the icon");
    }
}
