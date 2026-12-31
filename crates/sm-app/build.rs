// Finds libcef.so beside the program, as packaged, or where the build put it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && let Ok(dir) = std::env::var("DEP_GPUI_WEB_CEF")
    {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/chromium,-rpath,{dir}");
    }
}
