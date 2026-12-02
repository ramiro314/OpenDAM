//! The app's version, worked out from git by `build.rs`, which includes this file, so it holds
//! only pure functions. A merge on `main` is `YYYY.MM.DD.N`: its committer date, in the merge
//! commit's own timezone, and its place among that day's first-parent commits on `main`. Any
//! other build is the latest such merge it contains, then `-dev.<short hash>`, then `.dirty`
//! when tracked files have uncommitted changes.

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

/// Parses `git log --first-parent --format='%H %cd' --date=format:%Y.%m.%d` output.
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
}
