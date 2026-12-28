fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() { return Ok(()); }
    // GPUI reads the window icon from resource 1
    winresource::WindowsResource::new().set_icon_with_id("assets/app.ico", "1").compile()
}
