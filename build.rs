use std::{env, fs, path::PathBuf};

mod build_version;

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_version.rs");
    println!("cargo:rerun-if-changed=git-version.txt");
    let version = build_version::version(std::path::Path::new("."), env!("CARGO_PKG_VERSION"));
    println!("cargo:rustc-env=MINUTA_VERSION={version}");
    let file_version = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("icons/icon.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    let resources = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("minuta.rc");
    fs::write(
        &resources,
        format!(
            r#"
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {file_version}
PRODUCTVERSION {file_version}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Minuta\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "ProductName", "Minuta\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
        ),
    )
    .expect("write Windows resources");
    embed_resource::compile(&resources, embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows resources");
}
