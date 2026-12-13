// Runs before the app is compiled. Puts the icon in the .exe, for Explorer,
// the taskbar and shortcuts. Without the Windows resource compiler the app
// still builds, with the standard icon.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut resources = winresource::WindowsResource::new();
        resources.set_icon("assets/icon.ico");
        if let Err(e) = resources.compile() {
            println!("cargo:warning=The .exe has no icon: {e}");
        }
    }
}
