//! Gives AudioMixr.exe its icon and name.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "AudioMixr")
            .set("FileDescription", "AudioMixr")
            .compile()
            .expect("couldn't add the icon");
    }
}
