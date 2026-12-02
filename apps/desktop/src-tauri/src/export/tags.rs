//! Asset tags in the manifest (contract version 2, dungeon-game#180): each asset's tags as
//! their full paths in the tag tree (`Kit/Wall`), every one of them, sorted by UTF-16 code unit
//! and unique, so a re-export with the same tags writes the same bytes.

use std::collections::{HashMap, HashSet};

use sqlx::{Pool, Sqlite};

/// The tags of each asset among `ids`, by asset id, each as its full path in the tag tree,
/// sorted and unique (`sorted`). An asset with no tags has no entry. Tags are on every member of
/// a group, so an item's are its group's.
pub async fn read(
    pool: &Pool<Sqlite>,
    ids: &HashSet<&str>,
) -> sqlx::Result<HashMap<String, Vec<String>>> {
    let tags: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, parent_id FROM tags")
            .fetch_all(pool)
            .await?;
    let ids: Vec<&str> = ids.iter().copied().collect();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT asset_id, tag_id FROM asset_tags
         WHERE asset_id IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(&ids).expect("ids serialize"))
    .fetch_all(pool)
    .await?;
    let paths = paths(&tags);
    let mut by_asset: HashMap<String, Vec<String>> = HashMap::new();
    for (asset, tag) in rows {
        if let Some(path) = paths.get(tag.as_str()) {
            by_asset.entry(asset).or_default().push(path.clone());
        }
    }
    Ok(by_asset
        .into_iter()
        .map(|(asset, tags)| (asset, sorted(tags)))
        .collect())
}

/// Each tag's full path, its ancestors' names and its own joined with `/`, root first. A parent
/// cycle, which tag edits refuse, ends the path where it would repeat.
fn paths(tags: &[(String, String, Option<String>)]) -> HashMap<&str, String> {
    let by_id: HashMap<&str, (&str, Option<&str>)> = tags
        .iter()
        .map(|(id, name, parent)| (id.as_str(), (name.as_str(), parent.as_deref())))
        .collect();
    by_id
        .iter()
        .map(|(id, (name, parent))| {
            let mut names = vec![*name];
            let mut seen = HashSet::from([*id]);
            let mut next = *parent;
            while let Some(p) = next {
                let Some((name, parent)) = by_id.get(p).filter(|_| seen.insert(p)) else {
                    break;
                };
                names.push(name);
                next = *parent;
            }
            names.reverse();
            (*id, names.join("/"))
        })
        .collect()
}

/// `tags` sorted ordinally by UTF-16 code unit, case-sensitive, as the game checks them, without
/// duplicates (two tags can share a path).
pub fn sorted(mut tags: Vec<String>) -> Vec<String> {
    tags.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    tags.dedup();
    tags
}

/// Why the game would refuse `tag`, by the contract's rules on a tag's form, or `None` when it
/// wouldn't. Only the form is checked, never the name.
pub fn form_error(tag: &str) -> Option<&'static str> {
    let spaced = |s: &str| s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace);
    if tag.is_empty() {
        Some("a tag can't be empty")
    } else if tag.starts_with('/') || tag.ends_with('/') {
        Some("a tag can't start or end with /")
    } else if tag.split('/').any(str::is_empty) {
        Some("no tag in its path can have an empty name")
    } else if tag.split('/').any(spaced) {
        Some("no tag in its path can start or end with a space")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memory_library_pool;

    #[test]
    fn sorted_orders_by_utf16_code_unit_and_drops_duplicates() {
        let tags = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            sorted(tags(&[
                "Theme/Crypt",
                "Kit/Wall",
                "kit/Wall",
                "Kit/Wall",
                "Kit"
            ])),
            tags(&["Kit", "Kit/Wall", "Theme/Crypt", "kit/Wall"])
        );
        // U+FF5E is above every surrogate in code points but below them in UTF-16
        assert_eq!(sorted(tags(&["\u{FF5E}", "😀"])), tags(&["😀", "\u{FF5E}"]));
    }

    #[test]
    fn form_error_follows_the_contract_rules() {
        for ok in ["Kit", "Kit/Wall", "Theme/Old Crypt", "Nature/Rock/Big"] {
            assert_eq!(form_error(ok), None, "{ok}");
        }
        for bad in [
            "",
            "/Kit",
            "Kit/",
            "Kit//Wall",
            " Kit",
            "Kit ",
            "Kit/ Wall",
            "Kit /Wall",
            "Kit/Wall\n",
        ] {
            assert!(form_error(bad).is_some(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn read_gives_each_asset_its_tags_full_paths() {
        let pool = memory_library_pool().await;
        // The library schema keeps foreign keys off, so memberships need no asset rows
        for (id, name, parent) in [
            ("kit", "Kit", None),
            ("wall", "Wall", Some("kit")),
            ("theme", "Theme", None),
            ("crypt", "Crypt", Some("theme")),
            ("rock", "Rock", None),
        ] {
            sqlx::query("INSERT INTO tags (id, name, parent_id) VALUES (?, ?, ?)")
                .bind(id)
                .bind(name)
                .bind(parent)
                .execute(&pool)
                .await
                .unwrap();
        }
        for (asset, tag) in [
            ("a", "wall"),
            ("a", "crypt"),
            ("a", "kit"),
            ("b", "rock"),
            ("c", "rock"),
        ] {
            sqlx::query("INSERT INTO asset_tags (asset_id, tag_id) VALUES (?, ?)")
                .bind(asset)
                .bind(tag)
                .execute(&pool)
                .await
                .unwrap();
        }
        let tags = read(&pool, &HashSet::from(["a", "b"])).await.unwrap();
        assert_eq!(tags["a"], ["Kit", "Kit/Wall", "Theme/Crypt"]);
        assert_eq!(tags["b"], ["Rock"]);
        assert!(!tags.contains_key("c"), "c wasn't asked for");
    }

    #[test]
    fn paths_end_at_a_parent_cycle() {
        let tag = |id: &str, name: &str, parent: &str| {
            (id.to_string(), name.to_string(), Some(parent.to_string()))
        };
        let tags = vec![tag("a", "A", "b"), tag("b", "B", "a")];
        let paths = paths(&tags);
        assert_eq!(paths["a"], "B/A");
        assert_eq!(paths["b"], "A/B");
    }
}
