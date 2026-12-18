fn main() {
    #[cfg(feature = "webview")]
    {
        println!("cargo:rerun-if-changed=ui");
        tauri_build::build()
    }
    #[cfg(not(feature = "webview"))]
    {
        native_assets();
        println!("cargo:rerun-if-changed=icons/icon.ico");
        tauri_winres::WindowsResource::new()
            .set_icon("icons/icon.ico")
            .set("ProductName", "Minuta")
            .set("FileDescription", "Minuta")
            .compile()
            .expect("Windows application resources");
    }
}

// Use the original strings, prompts and icon paths as build-time data. The
// native executable neither evaluates the scripts nor loads HTML at runtime.
#[cfg(not(feature = "webview"))]
fn native_assets() {
    use std::{fs, path::PathBuf};
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=ui/i18n.js");
    println!("cargo:rerun-if-changed=ui/index.html");
    let catalog = fs::read_to_string("ui/i18n.js")
        .unwrap()
        .replace("\r\n", "\n");
    let json = catalog
        .split_once("const polishStrings=")
        .unwrap()
        .1
        .split_once("\n};")
        .unwrap()
        .0;
    fs::write(out.join("pl.json"), format!("{json}\n}}")).unwrap();
    let markup = fs::read_to_string("ui/index.html").unwrap();
    let mut assets = String::new();
    for tag in ["symbol", "button", "textarea"] {
        for block in markup.split(&format!("<{tag} ")).skip(1) {
            let Some((attrs, body)) = block.split_once('>') else {
                continue;
            };
            let Some((_, tail)) = attrs.split_once("id=\"") else {
                continue;
            };
            let id = tail.split('"').next().unwrap();
            let body = body.split(&format!("</{tag}>")).next().unwrap();
            if tag == "textarea" {
                assets.push_str(&format!("{id:?}=>{body:?},\n"));
                continue;
            }
            let paths = if tag == "symbol" {
                body
            } else if let Some((_, svg)) = body.split_once("<svg") {
                svg.split_once('>')
                    .unwrap()
                    .1
                    .split("</svg>")
                    .next()
                    .unwrap()
            } else {
                continue;
            };
            if paths.contains("<use") {
                continue;
            }
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{paths}</svg>"#
            );
            assets.push_str(&format!("{id:?}=>{svg:?},\n"));
        }
    }
    fs::write(
        out.join("native_assets.rs"),
        format!("fn asset(id:&str)->&'static str{{match id{{{assets}_=>\"\"}}}}"),
    )
    .unwrap();
}
