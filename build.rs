//! Puts Kaye's icon inside the .exe, so Explorer and pinned taskbar icons show it.

fn main() {
    println!("cargo:rerun-if-changed=assets/kaye.ico");
    // Building for a Mac, there's no .exe to put it in, see scripts/build-mac-app.sh.
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/kaye.ico");
        // A missing resource compiler shouldn't stop Kaye from building. The window
        // still gets its icon at runtime.
        if let Err(error) = resource.compile() {
            println!("cargo:warning=Couldn't embed the .exe icon: {error}");
        }
    }
}
