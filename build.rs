//! Embeds the application icon and file details in the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        // `main.rs` loads the window icon from this resource id.
        resource.set_icon_with_id("assets/icon.ico", "1");
        resource.set("ProductName", "Markdown Reader");
        resource.set("FileDescription", "Markdown Reader");
        resource.compile().expect("failed to embed the Windows resources");
    }
}
