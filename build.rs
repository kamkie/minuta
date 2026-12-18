fn main() {
    #[cfg(feature = "webview")]
    {
        println!("cargo:rerun-if-changed=ui");
        tauri_build::build()
    }
    #[cfg(not(feature = "webview"))]
    {
        println!("cargo:rerun-if-changed=icons/icon.ico");
        tauri_winres::WindowsResource::new()
            .set_icon("icons/icon.ico")
            .set("ProductName", "Minuta")
            .set("FileDescription", "Minuta")
            .compile()
            .expect("Windows application resources");
    }
}
