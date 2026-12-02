//! The app's version, worked out from git by `build.rs`, which includes this file, so it holds
//! only pure functions. A merge on `main` is `YYYY.MM.DD.N`: its committer date, in the merge
//! commit's own timezone, and its place among that day's first-parent commits on `main`. Any
//! other build is the latest such merge it contains, then `-dev.<short hash>`, then `.dirty`
//! when tracked files have uncommitted changes.

/// The `git log` arguments, before the ref, whose output `parse_main` reads: `main`'s
/// first-parent chain with each committer date in the commit's own timezone (`format:`, not
/// `format-local:`, which would use the builder's).
pub const MAIN_LOG_ARGS: [&str; 4] = [
    "log",
    "--first-parent",
    "--format=%H %cd",
    "--date=format:%Y.%m.%d",
];

/// What a build is stamped with: the app version and the full commit hash.
#[derive(Debug, PartialEq)]
pub struct BuildInfo {
    pub version: String,
    /// Empty when git couldn't name HEAD.
    pub commit: String,
}

/// A build's stamp: a non-blank `override_` (`OPENDAM_VERSION`) wins, trimmed, else the version
/// `derive` works out from `head`, else, without git, `unknown`.
pub fn build_info(
    override_: Option<&str>,
    head: Option<&str>,
    derive: impl FnOnce(&str) -> String,
) -> BuildInfo {
    let version = match (override_.map(str::trim), head) {
        (Some(v), _) if !v.is_empty() => v.to_string(),
        (_, Some(head)) => derive(head),
        _ => "unknown".to_string(),
    };
    BuildInfo {
        version,
        commit: head.unwrap_or_default().to_string(),
    }
}

/// A commit on `main`'s first-parent chain, as `git log --first-parent` lists it.
pub struct MainCommit<'a> {
    pub hash: &'a str,
    /// The committer date as `YYYY.MM.DD`, in the commit's own timezone.
    pub day: &'a str,
}

/// The version of `main` commit `index` in `main`, which lists `main`'s first-parent chain
/// newest first: its day, then how many commits of that day it is from the oldest, counting
/// itself.
pub fn release(main: &[MainCommit], index: usize) -> String {
    let day = main[index].day;
    let n = main[index..].iter().filter(|c| c.day == day).count();
    format!("{day}.{n}")
}

/// The version of a build at `head`, given `main`'s first-parent chain (newest first), whether
/// each commit of it is an ancestor of `head` (or `head` itself), and whether tracked files have
/// uncommitted changes.
pub fn version(
    main: &[MainCommit],
    is_ancestor: impl Fn(&str) -> bool,
    head: &str,
    dirty: bool,
) -> String {
    let base = main.iter().position(|c| is_ancestor(c.hash));
    let base_version = base.map_or_else(|| "unknown".to_string(), |i| release(main, i));
    if base.is_some_and(|i| main[i].hash == head) && !dirty {
        return base_version;
    }
    let short = &head[..head.len().min(7)];
    let suffix = if dirty { ".dirty" } else { "" };
    format!("{base_version}-dev.{short}{suffix}")
}

/// Parses the output of `git` with `MAIN_LOG_ARGS`.
pub fn parse_main(log: &str) -> Vec<MainCommit<'_>> {
    log.lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(hash, day)| MainCommit {
            hash,
            day: day.trim(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
cccccccccc 2026.12.02
bbbbbbbbbb 2026.12.01
aaaaaaaaaa 2026.12.01
9999999999 2026.12.01
8888888888 2026.11.05
";

    fn on_main(ancestors: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |hash| ancestors.contains(&hash)
    }

    #[test]
    fn a_merge_counts_its_day_from_the_oldest() {
        let main = parse_main(LOG);
        assert_eq!(release(&main, 0), "2026.12.02.1");
        assert_eq!(release(&main, 1), "2026.12.01.3");
        assert_eq!(release(&main, 2), "2026.12.01.2");
        assert_eq!(release(&main, 3), "2026.12.01.1");
        assert_eq!(release(&main, 4), "2026.11.05.1");
    }

    #[test]
    fn a_clean_build_of_a_main_commit_is_its_release() {
        let main = parse_main(LOG);
        let v = version(
            &main,
            on_main(&["aaaaaaaaaa", "9999999999"]),
            "aaaaaaaaaa",
            false,
        );
        assert_eq!(v, "2026.12.01.2");
    }

    #[test]
    fn a_dirty_build_of_a_main_commit_is_a_dev_build() {
        let main = parse_main(LOG);
        let v = version(&main, on_main(&["aaaaaaaaaa"]), "aaaaaaaaaa", true);
        assert_eq!(v, "2026.12.01.2-dev.aaaaaaa.dirty");
    }

    #[test]
    fn a_branch_build_names_the_latest_merge_it_contains() {
        let main = parse_main(LOG);
        let v = version(
            &main,
            on_main(&["bbbbbbbbbb", "aaaaaaaaaa"]),
            "1234567890ab",
            false,
        );
        assert_eq!(v, "2026.12.01.3-dev.1234567");
        let v = version(&main, on_main(&["bbbbbbbbbb"]), "1234567890ab", true);
        assert_eq!(v, "2026.12.01.3-dev.1234567.dirty");
    }

    #[test]
    fn a_build_without_main_is_unknown() {
        let main = parse_main(LOG);
        assert_eq!(
            version(&main, on_main(&[]), "1234567890ab", false),
            "unknown-dev.1234567"
        );
        assert_eq!(
            version(&[], on_main(&[]), "1234567890ab", false),
            "unknown-dev.1234567"
        );
    }

    #[test]
    fn a_non_blank_override_wins_trimmed() {
        let derived = |_: &str| -> String { panic!("an override derives nothing") };
        let info = build_info(Some("  1.2.3 \n"), Some("abc"), derived);
        assert_eq!(
            info,
            BuildInfo {
                version: "1.2.3".into(),
                commit: "abc".into()
            }
        );
    }

    #[test]
    fn a_blank_override_falls_through_to_git() {
        for blank in [Some(""), Some("  "), None] {
            let info = build_info(blank, Some("abc"), |head| format!("derived-{head}"));
            assert_eq!(info.version, "derived-abc");
            assert_eq!(info.commit, "abc");
        }
    }

    #[test]
    fn without_git_or_override_the_version_is_unknown() {
        for blank in [Some(" "), None] {
            let info = build_info(blank, None, |_| panic!("no head to derive from"));
            assert_eq!(
                info,
                BuildInfo {
                    version: "unknown".into(),
                    commit: String::new()
                }
            );
        }
        let info = build_info(Some("1.2.3"), None, |_| panic!("no head to derive from"));
        assert_eq!(info.version, "1.2.3");
        assert_eq!(info.commit, "");
    }

    /// Runs `MAIN_LOG_ARGS` over a repository whose commits carry offsets that put them on
    /// another day in UTC, and in the builder's timezone, than in their own.
    #[test]
    fn the_day_is_the_commits_own_not_utc_or_the_builders() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str], date: Option<&str>| {
            let mut cmd = std::process::Command::new("git");
            cmd.current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                // A builder 14 hours east of UTC, which format-local: would date by
                .env("TZ", "KIR-14")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args);
            if let Some(date) = date {
                cmd.env("GIT_AUTHOR_DATE", date)
                    .env("GIT_COMMITTER_DATE", date);
            }
            let out = cmd.output().expect("git runs");
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q"], None);
        for date in [
            // 17:00 UTC, the next day at +14
            "2026-12-01T09:00:00-08:00",
            // 07:30 UTC on 12-02
            "2026-12-01T23:30:00-08:00",
            // 15:30 UTC on 12-01
            "2026-12-02T00:30:00+09:00",
        ] {
            git(&["commit", "-q", "--allow-empty", "-m", date], Some(date));
        }

        let mut args = MAIN_LOG_ARGS.to_vec();
        args.push("HEAD");
        let log = git(&args, None);
        let main = parse_main(&log);
        let versions: Vec<String> = (0..main.len()).map(|i| release(&main, i)).collect();
        assert_eq!(versions, ["2026.12.02.1", "2026.12.01.2", "2026.12.01.1"]);
    }
}
