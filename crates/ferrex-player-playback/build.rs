fn main() {
    // Keep the Windows and webOS host implementations mutually exclusive.
    // A desktop build with every feature still uses the GPU compositor.
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let webos = target == "linux"
        && cfg!(feature = "webos")
        && !cfg!(feature = "mpv-vulkan-composited");
    let native_ui = cfg!(feature = "ui") && (webos || target == "windows");
    for (name, enabled) in
        [("ferrex_webos", webos), ("ferrex_native_ui", native_ui)]
    {
        println!("cargo:rustc-check-cfg=cfg({name})");
        if enabled {
            println!("cargo:rustc-cfg={name}");
        }
    }
    // Release profiles can intentionally omit platform VOs for licensing.
    // Rebuild the capability preflight whenever that package contract changes.
    println!("cargo:rerun-if-env-changed=FERREX_MPV_X11");
    println!("cargo:rerun-if-env-changed=FERREX_MPV_WINDOWS_PRESENTER");
}
