#[path = "../build_version.rs"]
mod build_version;

use build_version::version;
use std::{fs, process::Command};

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
    let dirty = format!("1.2.3+0.g{first}.dirty");
    assert_eq!(version(root, "1.2.3"), dirty);
    git(&["add", "sample"]);
    assert_eq!(version(root, "1.2.3"), dirty);
    git(&["commit", "-m", "change"]);
    git(&["tag", "v1.2.4-rc.1"]);
    let head = &git(&["rev-parse", "HEAD"])[..10];
    assert_eq!(version(root, "1.2.3"), format!("1.2.3+1.g{head}"));

    git(&["archive", "-o", "source.zip", "HEAD"]);
    let export = root.join("export");
    zip::ZipArchive::new(fs::File::open(root.join("source.zip")).unwrap())
        .unwrap()
        .extract(&export)
        .unwrap();
    for package in ["1.2.4-pr54", "1.2.4-rc.2"] {
        assert_eq!(version(&export, package), format!("{package}+1.g{head}"));
    }
}
