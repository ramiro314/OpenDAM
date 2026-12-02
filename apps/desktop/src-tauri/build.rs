use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

#[path = "src/version.rs"]
mod version;

fn main() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    app_version();
    tauri_build::build()
}

/// Sets `OPENDAM_VERSION` and `OPENDAM_COMMIT` for `env!` (see `src/version.rs`). An
/// `OPENDAM_VERSION` in the environment wins; without git the version is `unknown`.
fn app_version() {
    println!("cargo:rerun-if-env-changed=OPENDAM_VERSION");
    let head = git(&["rev-parse", "HEAD"]);
    let commit = head.clone().unwrap_or_default();
    println!("cargo:rustc-env=OPENDAM_COMMIT={commit}");

    let version = match (std::env::var("OPENDAM_VERSION"), head) {
        (Ok(v), _) if !v.trim().is_empty() => v.trim().to_string(),
        (_, Some(head)) => {
            watch_git();
            derive(&head)
        }
        _ => {
            println!("cargo:warning=git is unavailable and OPENDAM_VERSION is unset: the app version is \"unknown\"");
            "unknown".to_string()
        }
    };
    println!("cargo:rustc-env=OPENDAM_VERSION={version}");
}

fn derive(head: &str) -> String {
    let main_ref = ["origin/main", "main"]
        .into_iter()
        .find(|r| git(&["rev-parse", "--verify", "--quiet", r]).is_some());
    let log = main_ref
        .and_then(|r| {
            git(&[
                "log",
                "--first-parent",
                "--format=%H %cd",
                "--date=format:%Y.%m.%d",
                r,
            ])
        })
        .unwrap_or_default();
    let ancestors: HashSet<String> = git(&["rev-list", "HEAD"])
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    // --no-optional-locks keeps git from rewriting the index, which would rerun this script.
    let dirty = git(&[
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=no",
    ])
    .is_some_and(|s| !s.is_empty());
    version::version(
        &version::parse_main(&log),
        |hash| ancestors.contains(hash),
        head,
        dirty,
    )
}

/// Reruns this script when HEAD moves, and when sources change, so a build made after an edit
/// doesn't keep a clean version. Only paths that exist: cargo reruns a script on every build
/// for a missing one.
fn watch_git() {
    let mut paths = vec!["src".to_string(), "../src".to_string()];
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        paths.push(format!("{dir}/HEAD"));
    }
    if let Some(dir) = git(&["rev-parse", "--git-common-dir"]) {
        paths.push(format!("{dir}/packed-refs"));
        if let Some(branch) = git(&["symbolic-ref", "--quiet", "HEAD"]) {
            paths.push(format!("{dir}/{branch}"));
        }
    }
    for path in paths.iter().filter(|p| Path::new(p).exists()) {
        println!("cargo:rerun-if-changed={path}");
    }
}

/// A git command's trimmed stdout, or `None` when git is missing or the command fails.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
