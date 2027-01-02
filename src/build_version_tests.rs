#[path = "../build_version.rs"]
mod build_version;

use std::{fs, path::Path, process::Command};

fn version(root: &Path, package: &str) -> String {
    build_version::version(root, package).to_string()
}

#[test]
fn identifies_checkouts_and_exports() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    for file in ["git-version.txt", ".gitattributes"] {
        fs::copy(file, root.join(file)).unwrap();
    }
    assert_eq!(version(root, "1.2.3"), "1.2.3+unknown");
    git(&["init"]);
    git(&["config", "user.name", "Minuta Test"]);
    git(&["config", "user.email", "test@example.org"]);
    git(&["config", "commit.gpgsign", "false"]);
    fs::write(root.join("sample"), "original").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "release"]);
    let first = &git(&["rev-parse", "HEAD"])[..10];
    assert_eq!(version(root, "1.2.3"), format!("1.2.3+g{first}"));
    git(&["tag", "v1.2.3"]);
    assert_eq!(version(root, "1.2.3"), "1.2.3");
    fs::write(root.join("sample"), "changed").unwrap();
    let dirty = format!("1.2.4-dev+0.g{first}.dirty");
    assert_eq!(version(root, "1.2.3"), dirty);
    git(&["add", "sample"]);
    assert_eq!(version(root, "1.2.3"), dirty);
    git(&["commit", "-m", "change"]);
    git(&["tag", "v1.2.4-rc.1"]);
    let head = &git(&["rev-parse", "HEAD"])[..10];
    let dev = format!("1.2.4-dev+1.g{head}");
    assert_eq!(version(root, "1.2.3"), dev);
    assert_eq!(version(root, "1.2.4"), dev);
    assert_eq!(version(root, "1.3.0"), format!("1.3.0-dev+1.g{head}"));

    git(&["archive", "-o", "source.zip", "HEAD"]);
    let export = root.join("export");
    zip::ZipArchive::new(fs::File::open(root.join("source.zip")).unwrap())
        .unwrap()
        .extract(&export)
        .unwrap();
    assert_eq!(version(&export, "1.2.3"), dev);
    for package in ["1.2.4-pr54", "1.2.4-rc.2", "1.2.3-pr54"] {
        assert_eq!(version(&export, package), format!("{package}+1.g{head}"));
    }
    assert_eq!(
        version(&export, "1.2.4-rc.2+local"),
        format!("1.2.4-rc.2+local.1.g{head}")
    );
    git(&["tag", "v1.2.4"]);
    assert_eq!(version(root, "1.2.4"), "1.2.4");
    git(&["commit", "--allow-empty", "-m", "next cycle"]);
    let next = &git(&["rev-parse", "HEAD"])[..10];
    assert_eq!(version(root, "1.2.4"), format!("1.2.5-dev+1.g{next}"));
}
