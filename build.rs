// Gives the Windows executables their icon. Nothing to do on other targets.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || !std::path::Path::new("assets/app.ico").exists() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app.ico");
    res.set("ProductName", "RetroImpact");
    res.set("FileDescription", "RetroImpact");
    if let Err(e) = res.compile() {
        println!("cargo:warning=the executable has no icon: {e}");
    }
}
