use std::{fs, path::Path, process::Command};

pub fn version(root: &Path, package: &str) -> String {
    // git archive substitutes the same format that we query in a checkout.
    // An exported tree may itself live inside another checkout.
    let source = fs::read_to_string(root.join("git-version.txt")).unwrap_or_default();
    if !root.join(".git").exists() {
        return label(package, &source, false);
    }
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .ok()?;
        output.status.success().then(|| {
            String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_owned()
        })
    };

    // Cargo also needs to notice commits without source changes, tags, staging,
    // and edits outside src/. Resolve paths through Git for linked worktrees.
    if let Some(paths) = git(&[
        "rev-parse",
        "--git-path",
        "HEAD",
        "--git-path",
        "index",
        "--git-path",
        "refs/heads",
        "--git-path",
        "refs/tags",
        "--git-path",
        "packed-refs",
        "--git-path",
        "reftable",
    ]) {
        for path in paths.lines().filter(|path| root.join(path).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    if let Some(files) = git(&["ls-files", "-z"]) {
        for file in files.split_terminator('\0') {
            println!("cargo:rerun-if-changed={file}");
        }
    }
    let format = source
        .trim()
        .trim_start_matches("$Format:")
        .trim_end_matches('$');
    let revision = git(&[
        "log",
        "-1",
        "--no-show-signature",
        &format!("--format={format}"),
    ]);
    let status = git(&["--no-optional-locks", "status", "--porcelain", "-uno"]);
    match (revision, status) {
        (Some(revision), Some(status)) => label(package, &revision, !status.is_empty()),
        _ => label(package, "", false),
    }
}

fn label(package: &str, revision: &str, dirty: bool) -> String {
    let mut fields = revision.split_whitespace();
    let sha = fields.next().unwrap_or_default();
    let separator = if package.contains('+') { '.' } else { '+' };
    if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("{package}{separator}unknown");
    }
    let description = fields.next().unwrap_or_default();
    if !dirty && description.strip_prefix('v') == Some(package) {
        return package.to_owned();
    }
    let distance = if description.starts_with('v') {
        let count = description.split('-').nth(1).unwrap_or("0");
        format!("{}.", count.parse::<u64>().unwrap_or_default())
    } else {
        String::new()
    };
    let suffix = if dirty { ".dirty" } else { "" };
    format!("{package}{separator}{distance}g{}{suffix}", &sha[..10])
}
