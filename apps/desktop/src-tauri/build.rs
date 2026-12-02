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
    let override_ = std::env::var("OPENDAM_VERSION").ok();
    // Watched with an override too, so the commit stamped beside it follows HEAD.
    if head.is_some() {
        watch_git();
    }
    let info = version::build_info(override_.as_deref(), head.as_deref(), derive);
    if head.is_none() && info.version == "unknown" {
        println!("cargo:warning=git is unavailable and OPENDAM_VERSION is unset: the app version is \"unknown\"");
    }
    println!("cargo:rustc-env=OPENDAM_COMMIT={}", info.commit);
    println!("cargo:rustc-env=OPENDAM_VERSION={}", info.version);
}

fn derive(head: &str) -> String {
    let main_ref = ["origin/main", "main"]
        .into_iter()
        .find(|r| git(&["rev-parse", "--verify", "--quiet", r]).is_some());
    let log = main_ref
        .and_then(|r| {
            let mut args = version::MAIN_LOG_ARGS.to_vec();
            args.push(r);
            git(&args)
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
        // Git appends to HEAD's reflog on every commit, pull, reset and checkout, even when
        // the branch's ref is packed and its loose file is missing (git gc, git pack-refs).
        paths.push(format!("{dir}/logs/HEAD"));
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
