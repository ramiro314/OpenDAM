//! The structure pass: a library's folder tree, its packs, its support files, its format groups
//! with their bundled previews, and its 2D stacks, derived from the paths it has indexed
//! (docs/plans/smarter-big-collections/plan.md, "The structure pass"). `derive` is a pure function
//! over the paths, their sizes, what the license files and `datapackage.json` files say
//! (docs/plans/pack-metadata-files/plan.md), the renders' sizes and your edits to
//! packs (`pack_overrides`, which it never writes), and the pass writes only the folder rows and
//! `assets.support_role`, `assets.group_id` and `assets.bundled_preview` values that differ from
//! it, a render's size as its header gives it (`render_width`, `render_height`, and the
//! `render_read_bytes` and `render_read_mtime` it was read at), and the metadata of
//! the groups that form or grow (`apply_unions`). Every index run ends with the pass
//! (`watcher::index_paths`), and so does every command that changes the paths, through
//! `rebuild_library`. Nothing else writes `folders`, `support_role`, `group_id`,
//! `bundled_preview` or the `render_*` columns.

use serde::{Deserialize, Serialize};
use sqlx::{Pool, Sqlite};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::db::{Database, LibraryHandle};
use crate::export::packs::Origin;
use crate::export::textures::Convention;
use crate::models::AssetKind;
use crate::watcher::IndexLock;

/// Rows per write transaction, as in `watcher.rs`.
pub(crate) const BATCH: usize = 200;

/// File stems (lowercase) that mark the folder holding them as a pack, on a doc or an image.
/// A Readme marks nothing: `Archive/` and `Early access/` each hold one above several packs.
const MARKER_STEMS: [&str; 4] = ["license", "licence", "preview", "sample"];
/// Image stems (lowercase) that make a pack's cover images.
const COVER_STEMS: [&str; 2] = ["preview", "sample"];
/// Doc stems (lowercase) of a pack's license file, whose header names the pack.
const LICENSE_STEMS: [&str; 2] = ["license", "licence"];
const DOC_EXTENSIONS: [&str; 3] = ["txt", "md", "pdf"];
/// How much of a license file the pass reads for its header and license.
const HEADER_BYTES: u64 = 4096;
/// The version of `parse_license`. A license file read by an older one is read again once, so a
/// library indexed before a field existed gains it.
const LICENSE_PARSER: u32 = 1;
/// The name of a pack's Frictionless Data Package file, ignoring ASCII case: the only JSON file
/// the watcher indexes (plan pack-metadata-files C1).
const PACKAGE_FILE: &str = "datapackage.json";
/// The version of `parse_package`, stored with each read as `LICENSE_PARSER` is. Version 2 reads
/// the version, contributors, sources and license too.
const PACKAGE_PARSER: u32 = 2;
/// The largest `datapackage.json` the pass reads (plan pack-metadata-files D12).
const PACKAGE_BYTES: u64 = 1 << 20;
/// The formats a group picks its main item by (plan D12), best first. Every other format ranks
/// after them.
const MAIN_FORMATS: [&str; 5] = ["glb", "gltf", "fbx", "blend", "obj"];
/// The formats a folder of model copies is named after, ignoring case and an optional ` format`
/// or ` files` (`GLB format`, `FBX`, `obj files`). `fbx(unity)` and `fbx (unity)` are FBX
/// folders too.
const FORMAT_FOLDERS: [&str; 11] = [
    "glb", "gltf", "fbx", "obj", "blend", "dae", "stl", "3ds", "usd", "usdz", "ply",
];
/// The names (lowercase) of a folder of model renders, such as Kenney's `Previews/`.
const RENDER_FOLDERS: [&str; 3] = ["previews", "preview", "renders"];
/// The names (lowercase) of a folder of a sprite's copies at its default scale (plan C13).
const DEFAULT_SCALE_FOLDERS: [&str; 3] = ["default", "default size", "1x"];
/// The names (lowercase) of a folder of a sprite's copies at a larger scale.
const LARGER_SCALE_FOLDERS: [&str; 8] = ["double", "large", "retina", "hd", "2x", "3x", "4x", "x2"];
/// The names (lowercase) of a folder of a sprite's copies in one format.
const IMAGE_FORMAT_FOLDERS: [&str; 4] = ["png", "svg", "vector", "vectors"];
/// The endings (lowercase) of a folder name that make it a larger scale of the folder named
/// without them, such as `Sprites X2` beside `Sprites`.
const LARGER_SCALE_SUFFIXES: [&str; 4] = [" x2", " hd", " (2×)", " (2x)"];

/// One folder as the pass derives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// `None` for the root
    pub parent_path: Option<String>,
    pub name: String,
    pub is_pack: bool,
    /// Grid items with a visible file below the folder, at any depth: a format group counts
    /// once, and support files not at all.
    pub item_count: i64,
    /// Support files below the folder, at any depth
    pub hidden_count: i64,
    /// Format groups with a member below the folder and their main item outside it, such as a
    /// kit's models under `FBX format/`. A search for the folder finds those groups through their
    /// members, and finds every other item below it by the item's own path.
    pub split_groups: i64,
    /// A pack's info, stored as `folders.pack_json`; `None` for a folder that is no pack
    pub pack: Option<PackInfo>,
}

/// What the pass derives for one pack (plan C9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackInfo {
    /// The name shown: yours (`PackOverride::name`), else the `datapackage.json` title, else the
    /// license header's, else the folder's
    pub name: String,
    /// The cover's path: the image you chose, while it is an image in the pack, else the
    /// `datapackage.json` image, on the same terms, else the first `Preview*` cover image, else
    /// the first `Sample*` one, else its largest model (`PackFiles::model`), else the pack's
    /// first image, else its first visible file, each by path
    pub cover: Option<String>,
    /// Every cover image of the pack (its `Preview*` and `Sample*` images), by path
    #[serde(default)]
    pub gallery: Vec<String>,
    pub license: Option<LicenseFile>,
    /// The pack's `datapackage.json`, left out of `pack_json` for a pack without one, so its
    /// row stays as passes before it wrote it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageFile>,
    /// How many files of each kind (`AssetKind::as_str`) lie below the pack, at any depth,
    /// support files and group members included
    #[serde(default)]
    pub kinds: BTreeMap<String, i64>,
    /// The total size in bytes of those files
    #[serde(default)]
    pub size_bytes: i64,
}

/// A pack's license file: its first `License*` doc by path, directly inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseFile {
    pub path: String,
    /// What the pass read from the file (`parse_license`)
    #[serde(flatten)]
    pub text: LicenseText,
    /// The `LICENSE_PARSER` that read it, and the file's size and mtime then, so a rerun reads
    /// only a changed file. `derive` leaves them 0, and `rebuild` fills them from the file's row
    /// once it has read the file.
    #[serde(default)]
    pub parser: u32,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub modified_at: i64,
}

/// A pack's `datapackage.json`: the first directly inside it, by path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageFile {
    pub path: String,
    /// What the pass read from the file (`parse_package`), empty for a file it ignored
    #[serde(flatten)]
    pub meta: PackageMeta,
    /// The license shown: the first of `meta.licenses` with a `name`, a URL, or a file `path`
    /// that is an indexed doc (`txt`, `md` or `pdf`) in the pack, the only file "Open license"
    /// opens from the file (plan pack-metadata-files C8). Its `file_path` is kept only when it is
    /// such a doc. `derive` picks it on every pass, so the read cached in `meta` keeps every entry
    /// as the file wrote it, and a doc indexed later still counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<PackageLicense>,
    /// The `PACKAGE_PARSER` that read it, and the file's size and mtime then, as
    /// `LicenseFile` records them
    #[serde(default)]
    pub parser: u32,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub modified_at: i64,
}

/// What a `datapackage.json` says (`parse_package`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The `image`, relative to the library root and inside the file's folder
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The first contributor with the `publisher` role
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Every contributor with the `author` role, in order
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// The first http(s) `sources[].path`, else an http(s) `homepage`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// Every `licenses` entry with a `name`, an http(s) URL or a safe relative `path`, in order.
    /// `derive` picks the one shown (`PackageFile::license`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub licenses: Vec<PackageLicense>,
}

/// A `datapackage.json` license entry (plan pack-metadata-files C7, C8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageLicense {
    /// The kind its `name` names (`spdx_kind`)
    #[serde(default)]
    pub kind: LicenseKind,
    /// Its `name`, as written: an SPDX id such as `CC0-1.0`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its `path` when it is a safe relative path, relative to the library root and inside the
    /// file's folder. `derive` checks that it names an indexed doc (`PackageFile::license`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// Its `path` when it is an http(s) URL, which only a click on Open opens
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What a license file says (`parse_license`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "StoredLicenseText")]
pub struct LicenseText {
    pub kind: LicenseKind,
    /// Its Kenney header, if it has one
    pub header: Option<PackHeader>,
}

/// A `LicenseText` as `pack_json` stores it, including the `headerName` that passes before
/// `LicenseFile::parser` wrote instead of `header`. Such a license is read again, and if that
/// read fails it keeps the name it gave, as any unreadable license keeps what it said.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLicenseText {
    #[serde(default)]
    kind: LicenseKind,
    #[serde(default)]
    header: Option<PackHeader>,
    #[serde(default)]
    header_name: Option<String>,
}

impl From<StoredLicenseText> for LicenseText {
    fn from(stored: StoredLicenseText) -> Self {
        let header = stored.header.or_else(|| {
            stored.header_name.map(|name| PackHeader {
                name,
                version: None,
                author: None,
            })
        });
        LicenseText {
            kind: stored.kind,
            header,
        }
    }
}

/// The license a license file names (`license_kind`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LicenseKind {
    #[serde(rename = "CC0")]
    Cc0,
    #[serde(rename = "CC-BY")]
    CcBy,
    #[serde(rename = "CC-BY-SA")]
    CcBySa,
    #[serde(rename = "MIT")]
    Mit,
    #[serde(rename = "Apache-2.0")]
    Apache2,
    #[serde(rename = "OFL")]
    Ofl,
    /// Any other license, or text that names none
    #[default]
    #[serde(rename = "unknown")]
    Unknown,
}

/// A Kenney license header (`kenney_header`): `Car Kit (3.1)`, then `Created/distributed by
/// Kenney (www.kenney.nl)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackHeader {
    /// The first line without its version: `Car Kit`
    pub name: String,
    /// The version from the first line's parentheses: `3.1`
    pub version: Option<String>,
    /// The byline's name without what follows it in parentheses: `Kenney`
    pub author: Option<String>,
}

/// What you said a folder is, against what the pack rules detect (plan C8 rule 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum PackMark {
    /// "Mark as pack": a pack whatever the rules say, even inside another pack
    Pack,
    /// "Not a pack": neither a pack nor a marked folder to the pack rules, so the marked folders
    /// inside it can be packs
    NotPack,
}

/// Your edits to one folder's pack, a `pack_overrides` row. The pass reads them and never writes
/// them. A `None` field keeps what the pass derives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PackOverride {
    pub mark: Option<PackMark>,
    pub name: Option<String>,
    /// The license as you name it, shown in place of the one the license file names
    pub license: Option<String>,
    pub source_url: Option<String>,
    /// The cover image, relative to the library root
    pub cover_path: Option<String>,
    /// The game export's pack origin, in place of the inferred one (plan game-export C6)
    pub origin: Option<Origin>,
    /// The game export's normal-map convention, in place of the origin's default (C6)
    pub normal_convention: Option<Convention>,
}

/// Every folder's `PackOverride`, by the folder's path relative to the library root.
pub type Overrides = BTreeMap<String, PackOverride>;

/// The `pack_overrides` of the library DB at `pool`.
pub async fn read_overrides(pool: &Pool<Sqlite>) -> sqlx::Result<Overrides> {
    #[derive(sqlx::FromRow)]
    struct Row {
        path: String,
        #[sqlx(flatten)]
        edit: PackOverride,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT path, mark, name, license, source_url, cover_path, origin, normal_convention
         FROM pack_overrides",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.path, r.edit)).collect())
}

/// The `.mat` files of the imported packs that Unity owns, by path relative to the library
/// root: each `.mat` whose `.mat.meta` is in its pack's committed build (plan pack-import,
/// Unity-only files).
pub type UnityMaterials = HashSet<String>;

/// The `UnityMaterials` of the library DB at `pool`, from the manifest rows of each pack's
/// `current_build` and of no other build, so a failed or rolled back build hides nothing.
pub async fn read_unity_materials(pool: &Pool<Sqlite>) -> sqlx::Result<UnityMaterials> {
    let paths: Vec<String> = sqlx::query_scalar(
        "SELECT substr(o.path, 1, length(o.path) - length('.meta')) FROM import_outputs o
         JOIN import_packs p ON p.id = o.pack_id AND o.build_id = p.current_build
         WHERE o.path LIKE '%.mat.meta'",
    )
    .fetch_all(pool)
    .await?;
    Ok(paths.into_iter().collect())
}

/// Why a file is a pack's support file, hidden from the grid unless "Show hidden files" is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportRole {
    /// A doc (`txt`, `md`, `pdf`): a license, a readme
    Doc,
    /// A `Preview*` or `Sample*` image
    Cover,
    /// A model's render, its group's bundled preview (`model_previews`)
    ModelPreview,
    /// A Unity material of an imported pack (`UnityMaterials`), kept for Unity and the GLB
    /// conversion
    Unity,
}

impl SupportRole {
    pub fn as_str(self) -> &'static str {
        match self {
            SupportRole::Doc => "doc",
            SupportRole::Cover => "cover",
            SupportRole::ModelPreview => "model_preview",
            SupportRole::Unity => "unity",
        }
    }
}

/// What the pass derives for one library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Structure {
    /// Every folder by its path relative to the library root. The root is `""`.
    pub folders: BTreeMap<String, Folder>,
    /// The support role of each input path, in input order
    pub roles: Vec<Option<SupportRole>>,
    /// The format group of each input path, in input order: the input index of its main item,
    /// itself for the main item, or `None` for a file on its own
    pub groups: Vec<Option<usize>>,
    /// The bundled preview of each input path, in input order: the input index of its render,
    /// for a main item or a file on its own whose model has one, and `None` for every other file
    pub bundled_previews: Vec<Option<usize>>,
    /// The size of each render in input order, width then height, as `derive`'s lookup gave
    /// it, and `None` for a render whose size is unknown and for every other file
    pub render_sizes: Vec<Option<(u32, u32)>>,
}

impl Structure {
    /// Whether input path `i` is an item whose card shows its bundled preview: it has one, and
    /// the render fits a card (`fits`). Only such an item stays off the preview queue.
    pub fn pictured(&self, i: usize) -> bool {
        self.bundled_previews[i].is_some_and(|r| fits(self.render_sizes[r]))
    }
}

/// Whether a render of `size` (width, height) fits a card: both of its sides are at least the
/// thumbnail size, since cards cover their tile. One of unknown size doesn't (plan
/// small-bundled-previews D1, D9). `commands::asset::pictured` is the same rule in SQL.
pub fn fits(size: Option<(u32, u32)>) -> bool {
    size.is_some_and(|(w, h)| w.min(h) >= crate::preview::THUMB_SIZE)
}

/// The folder holding `path` (`""` for the root) and the file's name.
fn split_dir(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Every folder above `dir`, from the root down, excluding `dir` itself.
fn ancestors(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").filter(move |_| !dir.is_empty()).chain(
        dir.match_indices('/')
            .map(move |(end, _)| &dir[..end])
            .filter(|a| !a.is_empty()),
    )
}

/// Whether a file named `name` is a `datapackage.json`, ignoring ASCII case: the one check the
/// watcher indexes it by and the pass reads it by.
pub fn is_package_file(name: &str) -> bool {
    name.eq_ignore_ascii_case(PACKAGE_FILE)
}

/// A file's lowercase stem and extension, and whether it is a doc, an image or a model. A
/// `datapackage.json` is a doc too.
struct FileKind {
    stem: String,
    ext: String,
    is_doc: bool,
    is_package: bool,
    is_image: bool,
    is_model: bool,
}

impl FileKind {
    fn of(name: &str) -> Self {
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        let ext = ext.to_lowercase();
        let kind = AssetKind::from_extension(&ext);
        let is_package = is_package_file(name);
        FileKind {
            stem: stem.to_lowercase(),
            is_doc: is_package || DOC_EXTENSIONS.contains(&ext.as_str()),
            is_package,
            is_image: matches!(kind, AssetKind::Texture | AssetKind::Image),
            is_model: kind == AssetKind::Model3d,
            ext,
        }
    }

    /// The stem a model groups and matches its renders by: its own, less a final `_LOD<n>`.
    fn model_stem(&self) -> &str {
        split_lod(&self.stem).map_or(self.stem.as_str(), |(base, _)| base)
    }

    fn stem_starts_with(&self, stems: &[&str]) -> bool {
        stems.iter().any(|s| self.stem.starts_with(s))
    }

    fn is_marker(&self) -> bool {
        (self.is_doc || self.is_image) && self.stem_starts_with(&MARKER_STEMS)
    }

    fn is_license(&self) -> bool {
        self.is_doc && self.stem_starts_with(&LICENSE_STEMS)
    }

    fn support_role(&self) -> Option<SupportRole> {
        if self.is_doc {
            Some(SupportRole::Doc)
        } else if self.is_image && self.stem_starts_with(&COVER_STEMS) {
            Some(SupportRole::Cover)
        } else {
            None
        }
    }
}

/// The structure of a library holding the files at `paths` (relative, `/`-separated):
///
/// 1. **Folders:** the root, plus every folder with at least one file below it.
/// 2. **Packs** (plan C8): a folder is marked when a doc or an image directly inside it has a
///    stem starting with `license`, `licence`, `preview` or `sample`, ignoring case. The
///    outermost marked folder is the pack. Then the sibling rule: a folder that isn't inside a
///    pack and holds no pack is also one when its parent has at least 2 pack children and packs
///    are more than half of its child folders. Your overrides come last (rule 4): a folder
///    you said is "Not a pack" is neither marked nor a pack to these rules, so the marked folders
///    inside it can be packs, and one you marked as a pack is one, even inside another pack. A
///    folder directly holding a `datapackage.json` is one too, as if you had marked it, unless
///    you said it is "Not a pack" (plan pack-metadata-files C2).
/// 3. **Support roles** (C10): in a pack's own folder, or in a marked folder inside a pack, docs
///    are `Doc` and `Preview*`/`Sample*` images are `Cover`. A `.mat` in `unity`, an imported
///    pack's Unity material, is `Unity` wherever it is.
/// 4. **Format groups** (C11, `format_groups`): one model shipped in several formats or `_LOD<n>`
///    levels, and the copies of a file under format folders, form one grid item led by its main
///    item.
/// 5. **Bundled previews** (C12, `model_previews`): a render of a model is a `ModelPreview`
///    support file, and the model's main item records it: its first render by path that fits a
///    card (`fits`), else its first by path. `render_size` gives each render's size.
/// 6. **2D stacks** (C13, `stacks`): a sprite's scale and format copies (`Default/`, `Double/`,
///    `Vector/`) form a group too, led by its PNG at the default scale.
/// 7. **Counts:** each folder counts the grid items with a visible file below it, a group once,
///    and the support files below it.
/// 8. **Pack info** (C9): each pack's `datapackage.json`, which `read_package` reads, its cover,
///    which is the image you chose when it is still in the pack, else the file's `image` on the
///    same terms, else the files' own order (`PackFiles::cover`), its gallery and license file,
///    which `read_license` reads, its name, which is yours, else the file's `title`, else the
///    license's header name, else the folder's, and the files below it by kind with their total
///    size. The file's license `path` is kept as its
///    license only when it names an indexed `txt`, `md` or `pdf` file in the pack, and the license
///    shown is the first entry with a `name`, a URL or such a file.
///
/// Each file comes with its size in bytes. An override of a folder that holds no file does
/// nothing until files come back to it.
pub fn derive<'a>(
    files: impl IntoIterator<Item = (&'a str, i64)>,
    overrides: &Overrides,
    unity: &UnityMaterials,
    mut read_license: impl FnMut(&str) -> LicenseText,
    mut read_package: impl FnMut(&str) -> PackageMeta,
    mut render_size: impl FnMut(&str) -> Option<(u32, u32)>,
) -> Structure {
    let (paths, sizes): (Vec<&str>, Vec<i64>) = files.into_iter().unzip();
    let kinds: Vec<FileKind> = paths.iter().map(|p| FileKind::of(split_dir(p).1)).collect();

    let mut folders: BTreeMap<String, Folder> = BTreeMap::new();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut marked: HashSet<&str> = HashSet::new();
    let mut packaged: BTreeSet<&str> = BTreeSet::new();
    folders.insert(String::new(), folder(None, ""));
    for (path, kind) in paths.iter().zip(&kinds) {
        let (dir, _) = split_dir(path);
        if kind.is_marker() {
            marked.insert(dir);
        }
        if kind.is_package {
            packaged.insert(dir);
        }
        for (end, _) in path.match_indices('/') {
            let dir = &path[..end];
            if dir.is_empty() || folders.contains_key(dir) {
                continue;
            }
            let (parent, name) = split_dir(dir);
            folders.insert(dir.to_string(), folder(Some(parent), name));
            children.entry(parent).or_default().push(dir);
        }
    }

    // The outermost marked folders, then the sibling rule's packs, then your marks and the
    // folders holding a `datapackage.json`. A "Not a pack" folder still hides the support files
    // it holds inside a pack (`marked`).
    let mark = |dir: &str| overrides.get(dir).and_then(|o| o.mark);
    let markers: HashSet<&str> = marked
        .iter()
        .copied()
        .filter(|dir| mark(dir) != Some(PackMark::NotPack))
        .collect();
    let mut packs: BTreeSet<&str> = markers
        .iter()
        .copied()
        .filter(|dir| !ancestors(dir).any(|a| markers.contains(a)))
        .collect();
    let mut by_siblings: Vec<&str> = Vec::new();
    for (parent, kids) in &children {
        let pack_kids = kids.iter().filter(|k| packs.contains(*k)).count();
        if pack_kids < 2 || pack_kids * 2 <= kids.len() {
            continue;
        }
        if in_pack(&packs, parent) {
            continue;
        }
        by_siblings.extend(kids.iter().filter(|k| {
            !packs.contains(*k) && !holds_pack(&packs, k) && mark(k) != Some(PackMark::NotPack)
        }));
    }
    packs.extend(by_siblings);
    packs.extend(
        overrides
            .iter()
            .filter(|(dir, o)| o.mark == Some(PackMark::Pack) && folders.contains_key(*dir))
            .map(|(dir, _)| dir.as_str()),
    );
    packs.extend(
        packaged
            .into_iter()
            .filter(|dir| mark(dir) != Some(PackMark::NotPack)),
    );

    let mut roles: Vec<Option<SupportRole>> = paths
        .iter()
        .zip(&kinds)
        .map(|(path, kind)| {
            if kind.ext == "mat" && unity.contains(*path) {
                return Some(SupportRole::Unity);
            }
            let (dir, _) = split_dir(path);
            (packs.contains(dir) || (marked.contains(dir) && in_pack(&packs, dir)))
                .then(|| kind.support_role())
                .flatten()
        })
        .collect();
    let renders = model_previews(&paths, &kinds, &mut roles);
    let mut groups = format_groups(&paths, &kinds, &roles);
    stacks(&paths, &kinds, &roles, &mut groups);
    let mut render_sizes = vec![None; paths.len()];
    for (render, _) in &renders {
        render_sizes[*render] = render_size(paths[*render]);
    }
    let bundled_previews = bundled_previews(&paths, &groups, &renders, &render_sizes);

    // A file on its own counts toward the folders above it. A group counts once toward each
    // folder above any of its files, so every format folder of a kit counts all its models.
    let mut group_folders: HashMap<usize, Vec<&str>> = HashMap::new();
    for (i, path) in paths.iter().enumerate() {
        if roles[i].is_some() {
            for dir in ancestors(path) {
                folders
                    .get_mut(dir)
                    .expect("every ancestor has a row")
                    .hidden_count += 1;
            }
        } else if let Some(main) = groups[i] {
            group_folders
                .entry(main)
                .or_default()
                .extend(ancestors(path));
        } else {
            for dir in ancestors(path) {
                folders
                    .get_mut(dir)
                    .expect("every ancestor has a row")
                    .item_count += 1;
            }
        }
    }
    for (main, mut dirs) in group_folders {
        dirs.sort_unstable();
        dirs.dedup();
        let main_dirs: HashSet<&str> = ancestors(paths[main]).collect();
        for dir in dirs {
            let folder = folders.get_mut(dir).expect("every ancestor has a row");
            folder.item_count += 1;
            if !main_dirs.contains(dir) {
                folder.split_groups += 1;
            }
        }
    }
    let mut info = pack_files(&packs, &paths, &sizes, &kinds, &roles, &groups);
    let mut contents = pack_contents(&packs, &paths, &kinds, &sizes);
    let mut packages: HashMap<&str, PackageFile> = packs
        .iter()
        .filter_map(|pack| {
            let path = info.get(*pack)?.package?;
            let file = PackageFile {
                meta: read_package(path),
                path: path.to_string(),
                license: None,
                parser: 0,
                size_bytes: 0,
                modified_at: 0,
            };
            Some((*pack, file))
        })
        .collect();
    // The covers you chose, and the images and license files the packages name, that are indexed
    let chosen: HashSet<&str> = overrides
        .values()
        .filter_map(|o| o.cover_path.as_deref())
        .chain(packages.values().flat_map(|p| {
            let licenses = p
                .meta
                .licenses
                .iter()
                .filter_map(|l| l.file_path.as_deref());
            p.meta.image.as_deref().into_iter().chain(licenses)
        }))
        .collect();
    let indexed: HashSet<&str> = paths
        .iter()
        .copied()
        .filter(|path| chosen.contains(path))
        .collect();
    for pack in packs {
        let folder = folders.get_mut(pack).expect("a pack has a row");
        let files = info.remove(pack).unwrap_or_default();
        let mut package = packages.remove(pack);
        if let Some(file) = package.as_mut() {
            file.license = file.meta.licenses.iter().find_map(|license| {
                let file_path = license
                    .file_path
                    .clone()
                    .filter(|p| indexed.contains(p.as_str()) && is_document(p));
                let usable = license.id.is_some() || license.url.is_some() || file_path.is_some();
                usable.then(|| PackageLicense {
                    file_path,
                    ..license.clone()
                })
            });
        }
        let edit = overrides.get(pack);
        let usable = |c: &&str| indexed.contains(c) && cover_allowed(pack, c);
        let cover = edit
            .and_then(|o| o.cover_path.as_deref())
            .filter(usable)
            .or_else(|| package.as_ref()?.meta.image.as_deref().filter(usable))
            .or_else(|| files.cover())
            .map(str::to_string);
        let name = edit
            .and_then(|o| o.name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| package.as_ref()?.meta.title.clone());
        let license = files.license.map(|path| LicenseFile {
            text: read_license(path),
            path: path.to_string(),
            parser: 0,
            size_bytes: 0,
            modified_at: 0,
        });
        let (kinds, size_bytes) = contents.remove(pack).unwrap_or_default();
        folder.is_pack = true;
        folder.pack = Some(PackInfo {
            name: name
                .or_else(|| Some(license.as_ref()?.text.header.as_ref()?.name.clone()))
                .unwrap_or_else(|| folder.name.clone()),
            cover,
            gallery: files.gallery.iter().map(|p| p.to_string()).collect(),
            license,
            package,
            kinds,
            size_bytes,
        });
    }
    Structure {
        folders,
        roles,
        groups,
        bundled_previews,
        render_sizes,
    }
}

/// Whether the file at `path` is a doc by its extension (`txt`, `md` or `pdf`, ignoring case), the
/// only kind of file "Open license" opens (plan pack-metadata-files C8).
fn is_document(path: &str) -> bool {
    DOC_EXTENSIONS.contains(&FileKind::of(split_dir(path).1).ext.as_str())
}

/// Whether the file at `path` can be the cover of the pack at `pack` (`""` for the root), the
/// one rule "Use as pack cover", `set_pack_override` and `derive` all follow: an image, by the
/// pass's own reading of its extension, inside the pack.
pub fn cover_allowed(pack: &str, path: &str) -> bool {
    let inside = pack.is_empty() || path.starts_with(&format!("{pack}/"));
    inside && FileKind::of(split_dir(path).1).is_image
}

/// The renders among `paths` (plan C12): an image in a folder named `Previews`, `Preview` or
/// `Renders`, ignoring case, renders each model below that folder's parent whose lowercase stem
/// equals its own, either less a final `_LOD<n>`. Each render becomes a `ModelPreview` support
/// file in `roles`, and is returned with the models it renders, by input index. An image that
/// already has a role, or renders no model, stays as it is. So does one the webview can't display
/// itself (`.dds`, `.tga`): its card would show nothing whenever it has no thumbnail, while the
/// model it renders lost its own place on the preview queue.
fn model_previews(
    paths: &[&str],
    kinds: &[FileKind],
    roles: &mut [Option<SupportRole>],
) -> Vec<(usize, Vec<usize>)> {
    let mut models: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, kind) in kinds.iter().enumerate() {
        if kind.is_model {
            models.entry(kind.model_stem()).or_default().push(i);
        }
    }
    let mut renders = Vec::new();
    for (i, (path, kind)) in paths.iter().zip(kinds).enumerate() {
        if !kind.is_image
            || roles[i].is_some()
            || !crate::preview::is_webview_displayable(&kind.ext)
        {
            continue;
        }
        let (dir, _) = split_dir(path);
        let (parent, folder) = split_dir(dir);
        if dir.is_empty() || !RENDER_FOLDERS.contains(&folder.to_ascii_lowercase().as_str()) {
            continue;
        }
        let rendered: Vec<usize> = models
            .get(kind.model_stem())
            .into_iter()
            .flatten()
            .copied()
            .filter(|&m| reaches(parent, paths[m]))
            .collect();
        if !rendered.is_empty() {
            roles[i] = Some(SupportRole::ModelPreview);
            renders.push((i, rendered));
        }
    }
    renders
}

/// Whether a render in a folder below `parent` can render the model at `model`: the model is
/// below `parent` too, on whole path components, or `parent` is the library root.
fn reaches(parent: &str, model: &str) -> bool {
    parent.is_empty()
        || model
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether the file at `render`, which `model_previews` found to be a render, renders the file at
/// `model`, by its rule: a model below its folder's parent, with its stem.
pub fn renders(render: &str, model: &str) -> bool {
    let (dir, name) = split_dir(render);
    let kind = FileKind::of(split_dir(model).1);
    kind.is_model
        && FileKind::of(name).model_stem() == kind.model_stem()
        && reaches(split_dir(dir).0, model)
}

/// `Structure::bundled_previews` for `renders` as `model_previews` returns them: each rendered
/// model's main item, or the model itself when it is on its own, records its render. A render of
/// models in several groups is each group's preview, and an item rendered more than once takes
/// a render that fits a card (`fits`, by `sizes`) over one that doesn't, then the render whose
/// path sorts first ignoring case, as `format_groups` breaks ties.
fn bundled_previews(
    paths: &[&str],
    groups: &[Option<usize>],
    renders: &[(usize, Vec<usize>)],
    sizes: &[Option<(u32, u32)>],
) -> Vec<Option<usize>> {
    let key = |i: usize| (!fits(sizes[i]), paths[i].to_ascii_lowercase(), paths[i]);
    let mut bundled: Vec<Option<usize>> = vec![None; paths.len()];
    for (render, models) in renders {
        for &model in models {
            let item = groups[model].unwrap_or(model);
            if bundled[item].is_none_or(|b| key(*render) < key(b)) {
                bundled[item] = Some(*render);
            }
        }
    }
    bundled
}

/// The files of one pack that its info is chosen from, each the first by path but `model`.
#[derive(Default)]
struct PackFiles<'a> {
    preview: Option<&'a str>,
    sample: Option<&'a str>,
    /// The biggest grid item that is a model, with its size in bytes, ties by path
    model: Option<(i64, &'a str)>,
    image: Option<&'a str>,
    visible: Option<&'a str>,
    license: Option<&'a str>,
    package: Option<&'a str>,
    /// Every cover image, by path
    gallery: BTreeSet<&'a str>,
}

impl<'a> PackFiles<'a> {
    fn cover(&self) -> Option<&'a str> {
        self.preview
            .or(self.sample)
            .or(self.model.map(|(_, path)| path))
            .or(self.image)
            .or(self.visible)
    }
}

/// Keeps the lesser of `slot` and `path`.
fn first<'a>(slot: &mut Option<&'a str>, path: &'a str) {
    if slot.is_none_or(|p| path < p) {
        *slot = Some(path);
    }
}

/// Keeps the bigger of `slot` and `path`, the lesser path when their sizes tie.
fn biggest<'a>(slot: &mut Option<(i64, &'a str)>, size: i64, path: &'a str) {
    if slot.is_none_or(|(s, p)| size > s || (size == s && path < p)) {
        *slot = Some((size, path));
    }
}

/// The files each pack's info is chosen from. A file belongs to the innermost pack above it.
fn pack_files<'a>(
    packs: &BTreeSet<&str>,
    paths: &[&'a str],
    sizes: &[i64],
    kinds: &[FileKind],
    roles: &[Option<SupportRole>],
    groups: &[Option<usize>],
) -> HashMap<String, PackFiles<'a>> {
    let mut files: HashMap<String, PackFiles> = HashMap::new();
    for (i, ((path, kind), role)) in paths.iter().zip(kinds).zip(roles).enumerate() {
        let (dir, _) = split_dir(path);
        let Some(pack) = std::iter::once(dir)
            .chain(ancestors(dir).collect::<Vec<_>>().into_iter().rev())
            .find(|d| packs.contains(d))
        else {
            continue;
        };
        let entry = files.entry(pack.to_string()).or_default();
        // A grid item: a file on its own or a group's main item, never another member
        if role.is_none() && groups[i].is_none_or(|main| main == i) {
            first(&mut entry.visible, path);
            if kind.is_model {
                biggest(&mut entry.model, sizes[i], path);
            }
        }
        if kind.is_image {
            first(&mut entry.image, path);
            if *role == Some(SupportRole::Cover) {
                entry.gallery.insert(path);
                if kind.stem.starts_with("preview") {
                    first(&mut entry.preview, path);
                } else {
                    first(&mut entry.sample, path);
                }
            }
        }
        if dir == pack && kind.is_license() {
            first(&mut entry.license, path);
        }
        if dir == pack && kind.is_package {
            first(&mut entry.package, path);
        }
    }
    files
}

/// The files of each pack by kind, and their total size: every file below the pack, at any depth,
/// so an outer pack counts the files of a pack nested in it too.
fn pack_contents(
    packs: &BTreeSet<&str>,
    paths: &[&str],
    kinds: &[FileKind],
    sizes: &[i64],
) -> HashMap<String, (BTreeMap<String, i64>, i64)> {
    let mut contents: HashMap<String, (BTreeMap<String, i64>, i64)> = HashMap::new();
    for ((path, kind), size) in paths.iter().zip(kinds).zip(sizes) {
        let (dir, _) = split_dir(path);
        for pack in ancestors(dir)
            .chain(std::iter::once(dir))
            .filter(|d| packs.contains(d))
        {
            let (by_kind, total) = contents.entry(pack.to_string()).or_default();
            let name = AssetKind::from_extension(&kind.ext).as_str();
            *by_kind.entry(name.to_string()).or_default() += 1;
            *total += size;
        }
    }
    contents
}

/// What a license file's text says: the license it names (`license_kind`) and its Kenney header
/// (`kenney_header`).
pub fn parse_license(text: &str) -> LicenseText {
    LicenseText {
        kind: license_kind(text),
        header: kenney_header(text),
    }
}

/// What the `datapackage.json` at `path` says, from its `bytes`, or why the pass ignores it: not
/// UTF-8, not JSON, or not a JSON object (plan pack-metadata-files C5, C6). A leading byte order
/// mark is skipped. Each field is taken on its own, trimmed, and one that is empty or of the
/// wrong type is left out:
///
/// - `title`, `version` and `image`, which is joined to the file's folder, and left out unless it
///   is a safe relative path (`package_path`);
/// - the publisher, the first contributor with the `publisher` role, and the authors, every one
///   with the `author` role (`contributor`);
/// - the source URL, the first http(s) `sources[].path`, else an http(s) `homepage`;
/// - the licenses, every `licenses` entry with a `name`, or a `path` that is an http(s) URL or a
///   safe relative path (`package_license`), from which `derive` picks the one shown.
pub fn parse_package(path: &str, bytes: &[u8]) -> Result<PackageMeta, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let object = value.as_object().ok_or("not a JSON object")?;
    let string = |key: &str| json_string(object, key);
    let array = |key: &str| {
        object
            .get(key)
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
    };
    let (dir, _) = split_dir(path);
    let contributors: Vec<(String, Vec<String>)> =
        array("contributors").filter_map(contributor).collect();
    let with_role = |role: &'static str| {
        contributors
            .iter()
            .filter(move |(_, roles)| roles.iter().any(|r| r.eq_ignore_ascii_case(role)))
            .map(|(name, _)| name.clone())
    };
    let web = |url: Option<String>| url.filter(|u| crate::commands::folder::is_web_url(u));
    Ok(PackageMeta {
        title: string("title"),
        image: string("image").and_then(|image| package_path(dir, &image)),
        version: string("version"),
        publisher: with_role("publisher").next(),
        authors: with_role("author").collect(),
        source_url: array("sources")
            .find_map(|source| web(json_string(source.as_object()?, "path")))
            .or_else(|| web(string("homepage"))),
        licenses: array("licenses")
            .filter_map(|entry| package_license(dir, entry))
            .collect(),
    })
}

/// The string at `key` in `object`, trimmed, or `None` when it is empty or not a string.
fn json_string(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    let text = object.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A `datapackage.json` contributor's name and roles, or `None` when it isn't an object or has no
/// name. Its name is its `title`, else its `givenName` and `familyName` joined by a space. Its
/// roles are its `roles` when that is an array of strings, else its v1 `role` when that is a
/// string.
fn contributor(value: &serde_json::Value) -> Option<(String, Vec<String>)> {
    let object = value.as_object()?;
    let name = json_string(object, "title").or_else(|| {
        let parts: Vec<String> = ["givenName", "familyName"]
            .iter()
            .filter_map(|key| json_string(object, key))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    })?;
    let roles = object
        .get("roles")
        .and_then(|roles| roles.as_array())
        .and_then(|roles| {
            let roles = roles.iter().map(|r| Some(r.as_str()?.trim().to_string()));
            roles.collect::<Option<Vec<_>>>()
        })
        .or_else(|| Some(vec![json_string(object, "role")?]))
        .unwrap_or_default();
    Some((name, roles))
}

/// A `datapackage.json` license entry, or `None` when it isn't an object or has neither a `name`
/// nor a usable `path`: an http(s) URL, kept as `url`, or a safe relative path (`package_path`),
/// joined to `dir` as `file_path`. Its kind is the one its `name` names (`spdx_kind`).
fn package_license(dir: &str, value: &serde_json::Value) -> Option<PackageLicense> {
    let object = value.as_object()?;
    let id = json_string(object, "name");
    let path = json_string(object, "path");
    let (url, file_path) = match path {
        Some(url) if crate::commands::folder::is_web_url(&url) => (Some(url), None),
        Some(path) => (None, package_path(dir, &path)),
        None => (None, None),
    };
    if id.is_none() && url.is_none() && file_path.is_none() {
        return None;
    }
    Some(PackageLicense {
        kind: id.as_deref().map_or(LicenseKind::Unknown, spdx_kind),
        id,
        title: json_string(object, "title"),
        file_path,
        url,
    })
}

/// The license an SPDX id names, matched as a whole id, ignoring ASCII case (plan
/// pack-metadata-files C7): `CC0-1.0`, `CC-BY-` or `CC-BY-SA-` and a version, with any port
/// suffix (`CC-BY-3.0-US`), `MIT`, `Apache-2.0`, and `OFL-1.0` or `OFL-1.1`, each with an
/// optional `-RFN` or `-no-RFN`. Anything else is `Unknown`: `CC-BY-NC-4.0`, `MIT-0`, an
/// expression such as `MIT OR Apache-2.0`, or a `LicenseRef-*`.
pub fn spdx_kind(id: &str) -> LicenseKind {
    let id = id.trim().to_ascii_lowercase();
    let versioned = |prefix: &str| {
        id.strip_prefix(prefix).is_some_and(|version| {
            version.starts_with(|c: char| c.is_ascii_digit())
                && version
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        })
    };
    let ofl = ["ofl-1.0", "ofl-1.1"].iter().any(|v| {
        ["", "-rfn", "-no-rfn"]
            .iter()
            .any(|s| id == format!("{v}{s}"))
    });
    match id.as_str() {
        "cc0-1.0" => LicenseKind::Cc0,
        "mit" => LicenseKind::Mit,
        "apache-2.0" => LicenseKind::Apache2,
        _ if ofl => LicenseKind::Ofl,
        _ if versioned("cc-by-sa-") => LicenseKind::CcBySa,
        _ if versioned("cc-by-") => LicenseKind::CcBy,
        _ => LicenseKind::Unknown,
    }
}

/// `relative`, a path in a `datapackage.json` in folder `dir`, as a path relative to the library
/// root, or `None` when it isn't a safe POSIX path inside `dir`: empty, absolute, with a `\`, an
/// empty segment (which a URL's `://` has) or a segment that is `..` or starts with `.` (plan
/// pack-metadata-files C8).
fn package_path(dir: &str, relative: &str) -> Option<String> {
    let safe = !relative.contains('\\')
        && relative
            .split('/')
            .all(|segment| !segment.is_empty() && !segment.starts_with('.'));
    match (safe, dir) {
        (false, _) => None,
        (true, "") => Some(relative.to_string()),
        (true, dir) => Some(format!("{dir}/{relative}")),
    }
}

/// `text` in lowercase, with each run of whitespace as one space.
fn squash(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Kenney license header: its first line (`Car Kit (3.1)`) gives the name, without the version
/// in parentheses, when the next line names Kenney as the author (`Created/distributed by Kenney
/// (www.kenney.nl)` or `by Kenney Vleugels (Kenney.nl)`), which gives the author. `None` for any
/// other text, such as an MIT or CC license.
pub fn kenney_header(text: &str) -> Option<PackHeader> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let title = lines.next()?;
    let byline = lines
        .next()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let lower = byline.to_lowercase();
    let by = ["created/distributed by ", "by "]
        .iter()
        .find(|by| lower.starts_with(*by))?;
    let author = byline.get(by.len()..)?;
    let author = author.split(" (").next().unwrap_or(author).trim();
    if !author.to_lowercase().starts_with("kenney") {
        return None;
    }
    // Drops a version such as ` (3.1)` or ` (1.5A)`, wherever it sits.
    let mut name = title.to_string();
    let mut version = None;
    if let Some(start) = name.find(" (") {
        let rest = &name[start + 2..];
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            if let Some(len) = rest.find(')') {
                version = Some(rest[..len].trim().to_string());
                name.replace_range(start..start + 2 + len + 1, "");
            }
        }
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(PackHeader {
        name,
        version,
        author: Some(author.to_string()),
    })
}

/// How each name or URL of a license is told apart from its neighbors: given the text after it,
/// the license it names, or `None` when it names another (`CC BY-NC` after `cc by`).
type Classify = fn(&str) -> Option<LicenseKind>;

/// The names and URLs `license_kind` looks for, in lowercase with single spaces.
const LICENSE_NAMES: [(&str, Classify); 16] = [
    ("creativecommons.org/publicdomain/zero", |_| {
        Some(LicenseKind::Cc0)
    }),
    ("cc0", |_| Some(LicenseKind::Cc0)),
    ("creative commons zero", |_| Some(LicenseKind::Cc0)),
    ("creativecommons.org/licenses/by", |rest| {
        if rest.starts_with('/') {
            Some(LicenseKind::CcBy)
        } else if rest.starts_with("-sa/") {
            Some(LicenseKind::CcBySa)
        } else {
            None
        }
    }),
    ("cc-by", cc_by),
    ("cc by", cc_by),
    // `license_kind` turns it into another license when the text names NonCommercial or
    // NoDerivatives anywhere.
    ("creative commons attribution", |rest| {
        if compact(rest).starts_with("sharealike") {
            Some(LicenseKind::CcBySa)
        } else {
            Some(LicenseKind::CcBy)
        }
    }),
    ("opensource.org/licenses/mit", |_| Some(LicenseKind::Mit)),
    ("mit license", |_| Some(LicenseKind::Mit)),
    // The MIT text itself, which many license files hold without its title
    ("permission is hereby granted, free of charge", |_| {
        Some(LicenseKind::Mit)
    }),
    ("apache.org/licenses/license-2.0", |_| {
        Some(LicenseKind::Apache2)
    }),
    ("apache-2.0", |_| Some(LicenseKind::Apache2)),
    ("apache license", |rest| {
        let rest = rest.trim_start_matches([',', ' ', '-']);
        let rest = rest.strip_prefix("version ").unwrap_or(rest);
        rest.starts_with('2').then_some(LicenseKind::Apache2)
    }),
    ("open font license", |_| Some(LicenseKind::Ofl)),
    ("scripts.sil.org/ofl", |_| Some(LicenseKind::Ofl)),
    ("openfontlicense.org", |_| Some(LicenseKind::Ofl)),
];

/// `cc-by` or `cc by`, given the text after it: `-sa` makes it CC-BY-SA, and `-nc` or `-nd`, or
/// a letter (`cc bypass`), some other text.
fn cc_by(rest: &str) -> Option<LicenseKind> {
    let rest = rest.trim_start_matches(['-', ' ']);
    if rest.starts_with("sa") && !rest[2..].starts_with(|c: char| c.is_ascii_alphabetic()) {
        Some(LicenseKind::CcBySa)
    } else if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        None
    } else {
        Some(LicenseKind::CcBy)
    }
}

/// `text` without spaces, hyphens, commas and parentheses, so a license's wordings compare alike:
/// `Non-Commercial`, `Non Commercial` and `NonCommercial`, or `by-nc` and `BY NC`.
fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, ' ' | '-' | ',' | '(' | ')'))
        .collect()
}

/// What a Creative Commons license adds that makes it neither CC-BY nor CC-BY-SA, as `compact`
/// spells it: NonCommercial (`noncommercial`, `by-nc`) or NoDerivatives (`noderiv`, `by-nd`).
const CC_RESTRICTIONS: [&str; 4] = ["noncommercial", "noderiv", "bync", "bynd"];

/// The license `text` names first, by its name or its URL, ignoring case: CC0, CC-BY, CC-BY-SA,
/// MIT, Apache-2.0 or OFL. A name counts only as a word of its own, so `permit licensees` names
/// no MIT license. A CC-BY or CC-BY-SA in text that also names NonCommercial or NoDerivatives is
/// another license. `Unknown` when it names none of them.
pub fn license_kind(text: &str) -> LicenseKind {
    let text = squash(text);
    let kind = LICENSE_NAMES
        .iter()
        .filter_map(|(name, classify)| {
            text.match_indices(name)
                .filter(|(at, _)| !text[..*at].ends_with(|c: char| c.is_alphanumeric()))
                .find_map(|(at, _)| Some((at, classify(&text[at + name.len()..])?)))
        })
        .min_by_key(|(at, _)| *at)
        .map_or(LicenseKind::Unknown, |(_, kind)| kind);
    let restricted = || {
        let text = compact(&text);
        CC_RESTRICTIONS.iter().any(|r| text.contains(r))
    };
    match kind {
        LicenseKind::CcBy | LicenseKind::CcBySa if restricted() => LicenseKind::Unknown,
        kind => kind,
    }
}

/// A format's place in `MAIN_FORMATS`, ignoring case: lower is better, and every format not
/// listed ranks last.
pub fn format_rank(ext: &str) -> usize {
    let ext = ext.to_ascii_lowercase();
    MAIN_FORMATS
        .iter()
        .position(|f| *f == ext)
        .unwrap_or(MAIN_FORMATS.len())
}

/// `stem` split at a final `_LOD<n>`, in any case: the name before it and its level. `None` for a
/// stem with no such suffix, one with no separator (`RockLOD1`) or nothing before it (`_LOD1`).
pub fn split_lod(stem: &str) -> Option<(&str, u32)> {
    let digits = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let (base, mark) = digits.split_at_checked(digits.len().checked_sub(4)?)?;
    if base.is_empty() || !mark.eq_ignore_ascii_case("_lod") {
        return None;
    }
    Some((base, stem[digits.len()..].parse().ok()?))
}

/// A model's place among its group's files, by its `file_name` and `extension`, lower is better:
/// no `_LOD<n>` suffix, then each level from `_LOD0` up, each by `format_rank`.
pub fn member_rank(file_name: &str, extension: &str) -> (Option<u32>, usize) {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    (
        split_lod(stem).map(|(_, level)| level),
        format_rank(extension),
    )
}

/// The format a folder named `name` holds copies in, if it is a format folder.
fn format_folder(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    if name == "fbx(unity)" || name == "fbx (unity)" {
        return Some("fbx");
    }
    let base = name
        .strip_suffix(" format")
        .or_else(|| name.strip_suffix(" files"))
        .unwrap_or(&name);
    FORMAT_FOLDERS.iter().copied().find(|f| *f == base)
}

/// `dir` without its format folders, and the best `format_rank` among them, `None` when it has
/// none.
fn strip_format_folders(dir: &str) -> (String, Option<usize>) {
    let mut best = None;
    let kept: Vec<&str> = dir
        .split('/')
        .filter(|name| match format_folder(name) {
            Some(format) => {
                let rank = format_rank(format);
                best = Some(best.map_or(rank, |b: usize| b.min(rank)));
                false
            }
            None => true,
        })
        .collect();
    (kept.join("/"), best)
}

/// The format groups of `paths` (plan C11), as `Structure::groups` holds them:
///
/// - **Models** group when their lowercase stems are equal less a final `_LOD<n>` (`split_lod`),
///   and so are their folders once format folders are taken out (`Models/GLB format/barrel.glb`,
///   `Models/FBX format/barrel.fbx`), which includes models side by side in one folder. The main
///   item has no suffix, else `_LOD0`, else the lowest level, then the best `format_rank`.
/// - **Other files under format folders** group the same way when their extensions are equal
///   too, such as a kit's `colormap.png` copies. The main item is the copy under the best format
///   folder.
///
/// Ties break by path, ignoring ASCII case as SQLite's `NOCASE` does. Support files never group.
fn format_groups(
    paths: &[&str],
    kinds: &[FileKind],
    roles: &[Option<SupportRole>],
) -> Vec<Option<usize>> {
    // (folder without format folders, stem, extension of a copy that isn't a model)
    type Key<'k> = (String, &'k str, Option<&'k str>);
    // (level of a model with an `_LOD<n>` suffix, format)
    type Rank = (Option<u32>, usize);
    let mut candidates: HashMap<Key, Vec<(Rank, usize)>> = HashMap::new();
    for (i, (path, kind)) in paths.iter().zip(kinds).enumerate() {
        if roles[i].is_some() {
            continue;
        }
        let (dir, best_folder) = strip_format_folders(split_dir(path).0);
        let (key, rank) = if kind.is_model {
            let rank = member_rank(split_dir(path).1, &kind.ext);
            ((dir, kind.model_stem(), None), rank)
        } else if let Some(rank) = best_folder {
            (
                (dir, kind.stem.as_str(), Some(kind.ext.as_str())),
                (None, rank),
            )
        } else {
            continue;
        };
        candidates.entry(key).or_default().push((rank, i));
    }

    let mut groups = vec![None; paths.len()];
    form_groups(paths, candidates.into_values(), &mut groups);
    groups
}

/// Records in `groups` each of `candidates` that holds more than one file, as (rank, input
/// index) pairs: the file with the lowest rank leads it, ties broken by path, ignoring ASCII case
/// as SQLite's `NOCASE` does.
fn form_groups<R: Ord>(
    paths: &[&str],
    candidates: impl IntoIterator<Item = Vec<(R, usize)>>,
    groups: &mut [Option<usize>],
) {
    for files in candidates.into_iter().filter(|f| f.len() > 1) {
        let (_, main) = files
            .iter()
            .min_by(|(rank_a, a), (rank_b, b)| {
                let (a, b) = (paths[*a], paths[*b]);
                rank_a
                    .cmp(rank_b)
                    .then_with(|| {
                        a.bytes()
                            .map(|c| c.to_ascii_lowercase())
                            .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
                    })
                    .then_with(|| a.cmp(b))
            })
            .expect("a group has files");
        let main = *main;
        for (_, i) in files {
            groups[i] = Some(main);
        }
    }
}

/// What a folder named `name` says about the sprite copies inside it (plan C13).
#[derive(Debug, PartialEq, Eq)]
enum StackFolder {
    /// A scale or format folder, which a stack's folder leaves out: `Default`, `Double (128px)`,
    /// `Vector`. `larger` is true for a scale above the default.
    Copies { larger: bool },
    /// A folder named after another with a larger scale's ending, which a stack's folder names
    /// as that other: `Sprites X2`, `Poses HD`, `Dark (2×)`.
    LargerOf(String),
}

/// The folder `name` is in a 2D stack's terms, if it is a scale or format folder, ignoring case
/// and a parenthesized note (`Default (64px)`).
fn stack_folder(name: &str) -> Option<StackFolder> {
    let lower = name.to_lowercase();
    let base = match lower.rsplit_once(" (") {
        Some((base, note)) if note.ends_with(')') => base,
        _ => lower.as_str(),
    };
    if DEFAULT_SCALE_FOLDERS.contains(&base) || IMAGE_FORMAT_FOLDERS.contains(&base) {
        return Some(StackFolder::Copies { larger: false });
    }
    if LARGER_SCALE_FOLDERS.contains(&base) {
        return Some(StackFolder::Copies { larger: true });
    }
    LARGER_SCALE_SUFFIXES
        .iter()
        .find(|suffix| lower.ends_with(*suffix) && lower.len() > suffix.len())
        .map(|suffix| StackFolder::LargerOf(lower[..lower.len() - suffix.len()].to_string()))
}

/// `dir` as a 2D stack's folder (lowercase, without its scale and format folders, each folder
/// with a larger scale's ending named as the folder it scales), and whether it holds a larger
/// scale than the default.
fn strip_stack_folders(dir: &str) -> (String, bool) {
    let mut larger = false;
    let kept: Vec<String> = dir
        .split('/')
        .filter_map(|name| match stack_folder(name) {
            Some(StackFolder::Copies { larger: l }) => {
                larger |= l;
                None
            }
            Some(StackFolder::LargerOf(base)) => {
                larger = true;
                Some(base)
            }
            None => Some(name.to_lowercase()),
        })
        .collect();
    (kept.join("/"), larger)
}

/// Adds the 2D stacks of `paths` (plan C13) to `groups`: images (`texture` and `image` kinds)
/// that are in no group and are no support file stack when their lowercase stems are equal, and
/// so are their folders once scale and format folders are taken out (`PNG/Blue/Default/`,
/// `PNG/Blue/Double/` and `Vector/Blue/` are all `Blue/`). Style and color folders (`Dark`,
/// `Blue`) are none of these, so their sprites stay apart. The main item is a PNG before other
/// formats, then a copy at the default scale (in no scale folder, or in `Default`, `Default size`
/// or `1x`) before larger ones, then the path that sorts first ignoring case.
fn stacks(
    paths: &[&str],
    kinds: &[FileKind],
    roles: &[Option<SupportRole>],
    groups: &mut [Option<usize>],
) {
    // (folder without scale and format folders, stem)
    type Key<'k> = (String, &'k str);
    // (not a PNG, at a larger scale)
    type Rank = (bool, bool);
    let mut candidates: HashMap<Key, Vec<(Rank, usize)>> = HashMap::new();
    for (i, (path, kind)) in paths.iter().zip(kinds).enumerate() {
        if !kind.is_image || roles[i].is_some() || groups[i].is_some() {
            continue;
        }
        let (dir, larger) = strip_stack_folders(split_dir(path).0);
        candidates
            .entry((dir, kind.stem.as_str()))
            .or_default()
            .push(((kind.ext != "png", larger), i));
    }
    form_groups(paths, candidates.into_values(), groups);
}

/// Whether `dir` is a pack or lies inside one.
fn in_pack(packs: &BTreeSet<&str>, dir: &str) -> bool {
    packs.contains(dir) || ancestors(dir).any(|a| packs.contains(a))
}

/// Whether a pack lies below `dir`. Every path below `dir` starts with `dir/`, and those paths
/// sort together from `dir/` on.
fn holds_pack(packs: &BTreeSet<&str>, dir: &str) -> bool {
    let below = format!("{dir}/");
    packs
        .range::<str, _>((Bound::Included(below.as_str()), Bound::Unbounded))
        .next()
        .is_some_and(|p| p.starts_with(&below))
}

fn folder(parent_path: Option<&str>, name: &str) -> Folder {
    Folder {
        parent_path: parent_path.map(str::to_string),
        name: name.to_string(),
        is_pack: false,
        item_count: 0,
        hidden_count: 0,
        split_groups: 0,
        pack: None,
    }
}

/// One indexed file as the pass reads it.
#[derive(sqlx::FromRow)]
struct FileRow {
    id: String,
    file_path: String,
    extension: String,
    support_role: Option<String>,
    group_id: Option<String>,
    bundled_preview: Option<String>,
    preview_status: String,
    size_bytes: i64,
    modified_at: i64,
    render_width: Option<i64>,
    render_height: Option<i64>,
    render_read_bytes: Option<i64>,
    render_read_mtime: Option<i64>,
}

pub(crate) type FolderRow = (
    String,
    Option<String>,
    String,
    bool,
    i64,
    i64,
    i64,
    Option<String>,
);

/// A `pack_json` value as `PackInfo`; one that doesn't parse is rewritten by the pass.
pub(crate) fn parse_pack(json: Option<&str>) -> Option<PackInfo> {
    serde_json::from_str(json?).ok()
}

/// The license files and `datapackage.json` files the pass read before, each by path, from the
/// current `pack_json`s.
async fn known_files(pool: &Pool<Sqlite>) -> sqlx::Result<(KnownLicenses, KnownPackages)> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT pack_json FROM folders WHERE pack_json IS NOT NULL")
            .fetch_all(pool)
            .await?;
    let (mut licenses, mut packages) = (HashMap::new(), HashMap::new());
    for pack in rows.iter().filter_map(|(json,)| parse_pack(Some(json))) {
        if let Some(l) = pack.license {
            licenses.insert(l.path.clone(), l);
        }
        if let Some(p) = pack.package {
            packages.insert(p.path.clone(), p);
        }
    }
    Ok((licenses, packages))
}

type KnownLicenses = HashMap<String, LicenseFile>;
type KnownPackages = HashMap<String, PackageFile>;

/// What `datapackage.json` `file` said when the pass last read it, when its size and mtime
/// haven't changed since and the same `PACKAGE_PARSER` read it; `None` when it must be read
/// again. A file the pass ignored said nothing.
fn known_package(file: &FileRow, known: &KnownPackages) -> Option<PackageMeta> {
    known
        .get(&file.file_path)
        .filter(|p| {
            (p.parser, p.size_bytes, p.modified_at)
                == (PACKAGE_PARSER, file.size_bytes, file.modified_at)
        })
        .map(|p| p.meta.clone())
}

/// The bytes of the `datapackage.json` at `path`, read up to `PACKAGE_BYTES`, or why it is too
/// large: the one bounded read of the file, for the pass and for the game export's Check.
pub(crate) fn read_package_bytes(path: &Path) -> std::io::Result<Result<Vec<u8>, String>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path)?
        .take(PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(if read as u64 > PACKAGE_BYTES {
        Err(format!("larger than {PACKAGE_BYTES} bytes"))
    } else {
        Ok(bytes)
    })
}

/// What each `datapackage.json` of `files` (path and indexed size) below `root` says
/// (`parse_package`), why the pass ignores it, or why it couldn't be read. A file indexed or
/// read at more than `PACKAGE_BYTES` is ignored, and one indexed at more isn't opened. The reads
/// run on the blocking pool, as `read_license_files` does.
async fn read_package_files(
    root: &Path,
    files: Vec<(String, i64)>,
) -> HashMap<String, std::io::Result<Result<PackageMeta, String>>> {
    let too_large = || format!("larger than {PACKAGE_BYTES} bytes");
    let read_all = {
        let (root, files) = (root.to_path_buf(), files.clone());
        move || {
            files
                .into_iter()
                .map(|(path, size)| {
                    if u64::try_from(size).is_ok_and(|size| size > PACKAGE_BYTES) {
                        return (path, Ok(Err(too_large())));
                    }
                    let read = read_package_bytes(&root.join(&path))
                        .map(|bytes| bytes.and_then(|bytes| parse_package(&path, &bytes)));
                    (path, read)
                })
                .collect()
        }
    };
    tokio::task::spawn_blocking(read_all)
        .await
        .unwrap_or_else(|e| {
            let error = format!("the package reads stopped: {e}");
            files
                .into_iter()
                .map(|(path, _)| (path, Err(std::io::Error::other(error.clone()))))
                .collect()
        })
}

/// What license file `file` said when the pass last read it, when its size and mtime haven't
/// changed since and the same `LICENSE_PARSER` read it; `None` when it must be read again.
fn known_text(file: &FileRow, known: &KnownLicenses) -> Option<LicenseText> {
    known
        .get(&file.file_path)
        .filter(|l| {
            (l.parser, l.size_bytes, l.modified_at)
                == (LICENSE_PARSER, file.size_bytes, file.modified_at)
        })
        .map(|l| l.text.clone())
}

/// What each license file of `paths` below `root` says, from its first `HEADER_BYTES`, or why
/// it couldn't be read. The reads run on the blocking pool, off the async runtime, since a
/// library on a network share can take long to open each file.
async fn read_license_files(
    root: &Path,
    paths: Vec<String>,
) -> HashMap<String, std::io::Result<LicenseText>> {
    use std::io::Read;
    let read_all = {
        let (root, paths) = (root.to_path_buf(), paths.clone());
        move || {
            paths
                .into_iter()
                .map(|path| {
                    let mut head = Vec::new();
                    let text = std::fs::File::open(root.join(&path))
                        .and_then(|f| f.take(HEADER_BYTES).read_to_end(&mut head))
                        .map(|_| parse_license(&String::from_utf8_lossy(&head)));
                    (path, text)
                })
                .collect()
        }
    };
    tokio::task::spawn_blocking(read_all)
        .await
        .unwrap_or_else(|e| {
            let error = format!("the license reads stopped: {e}");
            paths
                .into_iter()
                .map(|path| (path, Err(std::io::Error::other(error.clone()))))
                .collect()
        })
}

/// The size render `file` had when the pass last read its header, when its size and mtime
/// haven't changed since; `None` when it must be read, because it never was, its last read
/// failed or it changed.
fn known_size(file: &FileRow) -> Option<(u32, u32)> {
    if (file.render_read_bytes, file.render_read_mtime)
        != (Some(file.size_bytes), Some(file.modified_at))
    {
        return None;
    }
    Some((
        u32::try_from(file.render_width?).ok()?,
        u32::try_from(file.render_height?).ok()?,
    ))
}

/// The size of each render of `paths` below `root`, from its header, or why it couldn't be
/// read. The reads run on the blocking pool, as `read_license_files` does.
async fn read_render_sizes(
    root: &Path,
    paths: Vec<String>,
) -> HashMap<String, image::ImageResult<(u32, u32)>> {
    let read_all = {
        let (root, paths) = (root.to_path_buf(), paths.clone());
        move || {
            paths
                .into_iter()
                .map(|path| {
                    let size = image::image_dimensions(root.join(&path));
                    (path, size)
                })
                .collect()
        }
    };
    tokio::task::spawn_blocking(read_all)
        .await
        .unwrap_or_else(|e| {
            let error = format!("the render reads stopped: {e}");
            paths
                .into_iter()
                .map(|path| {
                    let error = std::io::Error::other(error.clone());
                    (path, Err(image::ImageError::IoError(error)))
                })
                .collect()
        })
}

/// Records what the pass read of each render in `read`: its size with the `size_bytes` and
/// `modified_at` it was read at, or, when it couldn't be read, no read at all, so the next pass
/// reads it again (plan small-bundled-previews C2, D9). Writes only the rows that differ, in
/// transactions of `BATCH` rows, and returns how many it updated.
async fn apply_render_sizes(
    pool: &Pool<Sqlite>,
    by_path: &HashMap<&str, &FileRow>,
    read: &HashMap<String, image::ImageResult<(u32, u32)>>,
) -> sqlx::Result<usize> {
    type Read = [Option<i64>; 4];
    let changed: Vec<(&str, Read)> = read
        .iter()
        .map(|(path, size)| {
            let file = by_path[path.as_str()];
            let new: Read = match size {
                Ok((w, h)) => [
                    Some(i64::from(*w)),
                    Some(i64::from(*h)),
                    Some(file.size_bytes),
                    Some(file.modified_at),
                ],
                Err(_) => [None; 4],
            };
            (file, new)
        })
        .filter(|(file, new)| {
            *new != [
                file.render_width,
                file.render_height,
                file.render_read_bytes,
                file.render_read_mtime,
            ]
        })
        .map(|(file, new)| (file.id.as_str(), new))
        .collect();
    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (id, [width, height, bytes, mtime]) in chunk {
            sqlx::query(
                "UPDATE assets SET render_width = ?, render_height = ?, render_read_bytes = ?,
                     render_read_mtime = ?
                 WHERE id = ?",
            )
            .bind(width)
            .bind(height)
            .bind(bytes)
            .bind(mtime)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    Ok(changed.len())
}

/// Makes `folders` hold exactly `folders`, writing only the rows that differ, in transactions of
/// `BATCH` rows. Returns how many rows it inserted, updated or deleted.
async fn apply_folders(
    pool: &Pool<Sqlite>,
    folders: &BTreeMap<String, Folder>,
) -> sqlx::Result<usize> {
    let rows: Vec<FolderRow> = sqlx::query_as(
        "SELECT path, parent_path, name, is_pack, item_count, hidden_count, split_groups, pack_json
         FROM folders",
    )
    .fetch_all(pool)
    .await?;
    let current: HashMap<String, Folder> = rows
        .into_iter()
        .map(
            |(
                path,
                parent_path,
                name,
                is_pack,
                item_count,
                hidden_count,
                split_groups,
                pack_json,
            )| {
                let folder = Folder {
                    parent_path,
                    name,
                    is_pack,
                    item_count,
                    hidden_count,
                    split_groups,
                    pack: parse_pack(pack_json.as_deref()),
                };
                (path, folder)
            },
        )
        .collect();
    let changed: Vec<(&String, &Folder)> = folders
        .iter()
        .filter(|(path, folder)| current.get(*path) != Some(folder))
        .collect();
    let gone: Vec<&String> = current
        .keys()
        .filter(|path| !folders.contains_key(*path))
        .collect();

    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (path, folder) in chunk {
            let pack_json = folder
                .pack
                .as_ref()
                .map(|p| serde_json::to_string(p).expect("pack info serializes"));
            sqlx::query(
                "INSERT INTO folders (path, parent_path, name, is_pack, item_count, hidden_count,
                     split_groups, pack_json)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(path) DO UPDATE SET parent_path = excluded.parent_path,
                     name = excluded.name, is_pack = excluded.is_pack,
                     item_count = excluded.item_count, hidden_count = excluded.hidden_count,
                     split_groups = excluded.split_groups, pack_json = excluded.pack_json",
            )
            .bind(path)
            .bind(&folder.parent_path)
            .bind(&folder.name)
            .bind(folder.is_pack)
            .bind(folder.item_count)
            .bind(folder.hidden_count)
            .bind(folder.split_groups)
            .bind(pack_json)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    for chunk in gone.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for path in chunk {
            sqlx::query("DELETE FROM folders WHERE path = ?")
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(changed.len() + gone.len())
}

/// Sets `support_role` on each of `files` whose role differs from `roles` (in the same order),
/// in transactions of `BATCH` rows. Returns how many rows it updated.
async fn apply_roles(
    pool: &Pool<Sqlite>,
    files: &[FileRow],
    roles: &[Option<SupportRole>],
) -> sqlx::Result<usize> {
    let changed: Vec<(&str, Option<&str>)> = files
        .iter()
        .zip(roles)
        .map(|(file, role)| (file, role.map(SupportRole::as_str)))
        .filter(|(file, role)| file.support_role.as_deref() != *role)
        .map(|(file, role)| (file.id.as_str(), role))
        .collect();
    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (id, role) in chunk {
            sqlx::query("UPDATE assets SET support_role = ? WHERE id = ?")
                .bind(role)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(changed.len())
}

/// Sets `group_id` on each of `files` whose main item differs from `groups` (in the same order),
/// in transactions of `BATCH` rows. Returns how many rows it updated.
async fn apply_groups(
    pool: &Pool<Sqlite>,
    files: &[FileRow],
    groups: &[Option<usize>],
) -> sqlx::Result<usize> {
    let changed: Vec<(&str, Option<&str>)> = files
        .iter()
        .zip(groups)
        .map(|(file, main)| (file, main.map(|m| files[m].id.as_str())))
        .filter(|(file, main)| file.group_id.as_deref() != *main)
        .map(|(file, main)| (file.id.as_str(), main))
        .collect();
    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (id, main) in chunk {
            sqlx::query("UPDATE assets SET group_id = ? WHERE id = ?")
                .bind(main)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(changed.len())
}

/// The files a metadata write on `id` reaches (plan C20): every member of its group, the main
/// item included, or `id` alone for a file on its own. Support files never group, so a model's
/// bundled preview is never one. Rating, color label, favorite, description, tag and collection
/// writes all go through it, in their own transaction.
pub async fn group_members<'e, E>(executor: E, id: &str) -> sqlx::Result<Vec<String>>
where
    E: sqlx::Executor<'e, Database = Sqlite>,
{
    sqlx::query_scalar(
        "SELECT ?1 UNION SELECT id FROM assets WHERE group_id = (SELECT group_id FROM assets WHERE id = ?1)",
    )
    .bind(id)
    .fetch_all(executor)
    .await
}

/// The `library_meta` key recording that every group of a library had its metadata unioned
/// once. Groups formed before group writes existed (plan step 3) never were.
const GROUP_UNION_KEY: &str = "group_metadata_union";

/// One file's metadata, as a group's union reads it. Each field's default means unset.
#[derive(sqlx::FromRow)]
struct Metadata {
    rating: i64,
    color_label: String,
    is_favorite: bool,
    description: String,
}

/// Unions the metadata of every group that forms or grows (plan C14), or of every group once per
/// library (`GROUP_UNION_KEY`), in transactions of `BATCH` groups. Each member gets every tag and
/// collection a member has, and the main item's rating, color label, favorite, description and
/// game export edits (`export_edits`, plan game-export A7).
/// A field the main item leaves unset takes the first member's that is set, by path, so a GLB
/// that joins a rated FBX doesn't drop its rating. It runs before `apply_groups` and reads the
/// groups from `groups`, so a pass interrupted between the two unions again. A dissolved group's
/// files keep what they have. Returns how many groups it unioned.
async fn apply_unions(
    pool: &Pool<Sqlite>,
    files: &[FileRow],
    groups: &[Option<usize>],
) -> sqlx::Result<usize> {
    let all: bool =
        sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM library_meta WHERE key = ?)")
            .bind(GROUP_UNION_KEY)
            .fetch_one(pool)
            .await?;
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, main) in groups.iter().enumerate() {
        if let Some(main) = *main {
            members.entry(main).or_default().push(i);
        }
    }
    let changed: Vec<(usize, Vec<usize>)> = members
        .into_iter()
        .filter(|(main, group)| {
            all || group
                .iter()
                .any(|&i| files[i].group_id.as_deref() != Some(files[*main].id.as_str()))
        })
        .collect();
    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (main, group) in chunk {
            let mut group = group.clone();
            group.sort_by_key(|&i| (i != *main, files[i].file_path.to_ascii_lowercase()));
            let ids: Vec<&str> = group.iter().map(|&i| files[i].id.as_str()).collect();
            let ids = serde_json::to_string(&ids).expect("ids serialize");
            sqlx::query(
                "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id)
                 SELECT m.value, t.tag_id FROM json_each(?1) m
                 JOIN asset_tags t ON t.asset_id IN (SELECT value FROM json_each(?1))",
            )
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT OR IGNORE INTO collection_assets (collection_id, asset_id)
                 SELECT c.collection_id, m.value FROM json_each(?1) m
                 JOIN collection_assets c ON c.asset_id IN (SELECT value FROM json_each(?1))",
            )
            .bind(&ids)
            .execute(&mut *tx)
            .await?;

            let rows: Vec<Metadata> = sqlx::query_as(
                "SELECT a.rating, a.color_label, a.is_favorite, a.description
                 FROM json_each(?) m JOIN assets a ON a.id = m.value ORDER BY m.key",
            )
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?;
            let first = |set: fn(&Metadata) -> bool| rows.iter().find(|r| set(r));
            let rating = first(|r| r.rating != 0).map_or(0, |r| r.rating);
            let color_label = first(|r| r.color_label != "none" && !r.color_label.is_empty())
                .map_or("none", |r| r.color_label.as_str());
            let is_favorite = rows.iter().any(|r| r.is_favorite);
            let description =
                first(|r| !r.description.is_empty()).map_or("", |r| r.description.as_str());
            sqlx::query(
                "UPDATE assets SET rating = ?, color_label = ?, is_favorite = ?, description = ?
                 WHERE id IN (SELECT value FROM json_each(?))",
            )
            .bind(rating)
            .bind(color_label)
            .bind(is_favorite)
            .bind(description)
            .bind(&ids)
            .execute(&mut *tx)
            .await?;

            // Your game export edits (plan game-export A7): the main item's win, and each one it
            // leaves unset takes the first member's that has it, by path, as the fields above do
            let texts: Vec<String> = sqlx::query_scalar(
                "SELECT e.edits FROM json_each(?) m JOIN export_edits e ON e.asset_id = m.value
                 ORDER BY m.key",
            )
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?;
            let mut edits = crate::export::edits::Edits::new();
            for text in &texts {
                for (key, value) in crate::export::edits::parse(text) {
                    edits.entry(key).or_insert(value);
                }
            }
            if !edits.is_empty() {
                sqlx::query(
                    "INSERT INTO export_edits (asset_id, edits) SELECT value, ?2 FROM json_each(?1)
                     WHERE true ON CONFLICT(asset_id) DO UPDATE SET edits = excluded.edits",
                )
                .bind(&ids)
                .bind(serde_json::Value::Object(edits).to_string())
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
    }
    if all {
        sqlx::query(
            "INSERT INTO library_meta (key, value) VALUES (?, 'done')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(GROUP_UNION_KEY)
        .execute(pool)
        .await?;
    }
    Ok(changed.len())
}

/// Sets `bundled_preview` on each of `files` whose render differs from `bundled` (in the same
/// order), to the render's path, in transactions of `BATCH` rows. Returns how many rows it
/// updated.
async fn apply_bundled_previews(
    pool: &Pool<Sqlite>,
    files: &[FileRow],
    bundled: &[Option<usize>],
) -> sqlx::Result<usize> {
    let changed: Vec<(&str, Option<&str>)> = files
        .iter()
        .zip(bundled)
        .map(|(file, render)| (file, render.map(|r| files[r].file_path.as_str())))
        .filter(|(file, render)| file.bundled_preview.as_deref() != *render)
        .map(|(file, render)| (file.id.as_str(), render))
        .collect();
    for chunk in changed.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for (id, render) in chunk {
            sqlx::query("UPDATE assets SET bundled_preview = ? WHERE id = ?")
                .bind(render)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(changed.len())
}

/// Keeps group members and models whose bundled preview fits a card off the preview queue (plan
/// C15, narrowed by small-bundled-previews C4). A group member other than its main item comes
/// off the queue, keeping any thumbnail it has, unless it is its group's stand-in
/// (`preview_stand_ins`), and so does a pictured item (`Structure::pictured`). Any other file at
/// `none` whose format takes a preview goes on it: a new file, a member that became a main item
/// with no picture, a model whose render is too small, a stand-in, or a pack's cover image or a
/// render, which "Show hidden files" shows and pack and model cards picture. A file that already
/// has a preview keeps it.
/// `preview::unqueue` and `preview::enqueue` own how. Returns how many assets it changed.
async fn apply_previews(
    pool: &Pool<Sqlite>,
    files: &[FileRow],
    structure: &Structure,
) -> sqlx::Result<usize> {
    let waiting = crate::preview::assets_waiting_for_jobs(pool).await?;
    let stand_ins = preview_stand_ins(files, structure);
    let mut members = Vec::new();
    let mut items = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let main = structure.groups[i];
        if (main.is_some_and(|m| m != i) && !stand_ins.contains(&i)) || structure.pictured(i) {
            if file.preview_status == "pending" || waiting.contains(&file.id) {
                members.push(file.id.as_str());
            }
        } else if file.preview_status == "none" && crate::preview::needs_preview(&file.extension) {
            items.push(file.id.as_str());
        }
    }
    for chunk in members.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for id in chunk {
            crate::preview::unqueue(&mut tx, id).await?;
        }
        tx.commit().await?;
    }
    let now = chrono::Utc::now().timestamp_millis();
    for chunk in items.chunks(BATCH) {
        let mut tx = pool.begin().await?;
        for id in chunk {
            crate::preview::enqueue(&mut tx, id, now).await?;
        }
        tx.commit().await?;
    }
    Ok(members.len() + items.len())
}

/// The member that is previewed for its group, by index into `files`, for each group whose main
/// item's format takes no preview, such as a `.blend` beside an `.obj`, and that isn't pictured
/// (`Structure::pictured`): the previewable member that ranks first (`member_rank`), then by path ignoring case. The
/// card shows its thumbnail (`commands::asset`'s `ASSET_COLUMNS`), and `preview::claim_jobs`
/// lets its job through.
fn preview_stand_ins(files: &[FileRow], structure: &Structure) -> HashSet<usize> {
    let mut best: HashMap<usize, usize> = HashMap::new();
    let key = |i: usize| {
        let file = &files[i];
        (
            member_rank(split_dir(&file.file_path).1, &file.extension),
            file.file_path.to_ascii_lowercase(),
            file.file_path.clone(),
        )
    };
    for (i, main) in structure.groups.iter().enumerate() {
        let Some(main) = *main else { continue };
        if main == i
            || structure.pictured(main)
            || crate::preview::needs_preview(&files[main].extension)
            || !crate::preview::needs_preview(&files[i].extension)
        {
            continue;
        }
        best.entry(main)
            .and_modify(|b| {
                if key(i) < key(*b) {
                    *b = i;
                }
            })
            .or_insert(i);
    }
    best.into_values().collect()
}

/// What one run of the pass did (`pass`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PassRun {
    /// Rows written
    pub written: usize,
    /// Render headers read
    pub render_reads: usize,
}

/// Runs the pass on the library DB at `pool`, whose files lie below `root`: reads every indexed
/// path, derives the structure and applies it. It reads a pack's license file and its
/// `datapackage.json` only when the file's size or mtime changed since the last pass, and a
/// render's header only when the render has no read recorded or its size or mtime changed since.
/// Returns the rows written. The lock-free core of `rebuild_library`: the caller holds the
/// library's `index_lock` and advisory lock, or owns a pool no one else can reach yet.
pub async fn rebuild(pool: &Pool<Sqlite>, root: &Path) -> sqlx::Result<usize> {
    Ok(pass(pool, root).await?.written)
}

/// `rebuild`, saying what it did. It clears `structure_pending` as it starts, so a pass left
/// pending while it runs stays pending for the release that follows, and sets it again when it
/// fails, so a failed pass is still owed.
pub(crate) async fn pass(pool: &Pool<Sqlite>, root: &Path) -> sqlx::Result<PassRun> {
    #[cfg(test)]
    PASSES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(root.to_path_buf());
    sqlx::query("DELETE FROM library_meta WHERE key = ?")
        .bind(PENDING_KEY)
        .execute(pool)
        .await?;
    let run = derive_and_apply(pool, root).await;
    if run.is_err() {
        // Unless a command left it pending meanwhile, the flag says the pass failed, so the
        // release that follows doesn't retry it at once (`owed_to_release`).
        let marked = sqlx::query("INSERT OR IGNORE INTO library_meta (key, value) VALUES (?, ?)")
            .bind(PENDING_KEY)
            .bind(FAILED)
            .execute(pool)
            .await;
        if let Err(e) = marked {
            tracing::error!(target: "structure", "Could not leave a failed structure pass pending: {e}");
        }
    }
    run
}

/// The library root of every pass this process ran, for tests that check when passes run.
#[cfg(test)]
static PASSES: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// How many passes this process ran over the library at `root`.
#[cfg(test)]
pub(crate) fn passes_over(root: &Path) -> usize {
    let passes = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    passes.iter().filter(|r| *r == root).count()
}

/// `pass` once the flag is cleared.
async fn derive_and_apply(pool: &Pool<Sqlite>, root: &Path) -> sqlx::Result<PassRun> {
    let started = Instant::now();
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT id, file_path, extension, support_role, group_id, bundled_preview, preview_status,
                size_bytes, modified_at, render_width, render_height, render_read_bytes,
                render_read_mtime
         FROM assets",
    )
    .fetch_all(pool)
    .await?;
    let (known, known_packages) = known_files(pool).await?;
    let overrides = read_overrides(pool).await?;
    let unity = read_unity_materials(pool).await?;
    let by_path: HashMap<&str, &FileRow> =
        files.iter().map(|f| (f.file_path.as_str(), f)).collect();
    let inputs = || files.iter().map(|f| (f.file_path.as_str(), f.size_bytes));
    // Derive with the licenses, packages and render sizes already read, noting each file that
    // changed since. Only then read those, off the runtime, and derive again with what they say.
    let mut changed = Vec::new();
    let mut stale_packages = Vec::new();
    let mut stale_renders = Vec::new();
    let mut structure = derive(
        inputs(),
        &overrides,
        &unity,
        |path| {
            known_text(by_path[path], &known).unwrap_or_else(|| {
                changed.push(path.to_string());
                LicenseText::default()
            })
        },
        |path| {
            let file = by_path[path];
            known_package(file, &known_packages).unwrap_or_else(|| {
                stale_packages.push((path.to_string(), file.size_bytes));
                PackageMeta::default()
            })
        },
        |path| {
            let size = known_size(by_path[path]);
            if size.is_none() {
                stale_renders.push(path.to_string());
            }
            size
        },
    );
    let (mut unread, mut unread_packages) = (HashSet::new(), HashSet::new());
    let reads = changed.len();
    let render_reads = stale_renders.len();
    let package_reads = stale_packages.len();
    let read = if changed.is_empty() {
        HashMap::new()
    } else {
        read_license_files(root, changed).await
    };
    let packages = if stale_packages.is_empty() {
        HashMap::new()
    } else {
        read_package_files(root, stale_packages).await
    };
    let mut packages_ignored = 0;
    for (path, read) in &packages {
        if let Ok(Err(reason)) = read {
            tracing::warn!(target: "structure", "Ignoring {path}: {reason}");
            packages_ignored += 1;
        }
    }
    let sizes = if stale_renders.is_empty() {
        HashMap::new()
    } else {
        read_render_sizes(root, stale_renders).await
    };
    if !read.is_empty() || !packages.is_empty() || !sizes.is_empty() {
        structure = derive(
            inputs(),
            &overrides,
            &unity,
            |path| match read.get(path) {
                None => known_text(by_path[path], &known).unwrap_or_default(),
                Some(Ok(text)) => text.clone(),
                // An unreadable license keeps what it said last time, and records no read, so
                // the next pass tries it again.
                Some(Err(e)) => {
                    tracing::debug!(target: "structure", "Could not read {path}: {e}");
                    unread.insert(path.to_string());
                    known.get(path).map(|l| l.text.clone()).unwrap_or_default()
                }
            },
            // An ignored package says nothing, and an unreadable one is kept as a license is.
            |path| match packages.get(path) {
                None => known_package(by_path[path], &known_packages).unwrap_or_default(),
                Some(Ok(Ok(meta))) => meta.clone(),
                Some(Ok(Err(_))) => PackageMeta::default(),
                Some(Err(e)) => {
                    tracing::debug!(target: "structure", "Could not read {path}: {e}");
                    unread_packages.insert(path.to_string());
                    let known = known_packages.get(path);
                    known.map(|p| p.meta.clone()).unwrap_or_default()
                }
            },
            // An unreadable render is too small, and records no read (`apply_render_sizes`).
            |path| match sizes.get(path) {
                None => known_size(by_path[path]),
                Some(Ok(size)) => Some(*size),
                Some(Err(e)) => {
                    tracing::debug!(target: "structure", "Could not read the size of {path}: {e}");
                    None
                }
            },
        );
    }
    // A read license or package records the parser, size and mtime it was read with; an unread
    // one records none.
    for pack in structure
        .folders
        .values_mut()
        .filter_map(|f| f.pack.as_mut())
    {
        if let Some(license) = pack.license.as_mut().filter(|l| !unread.contains(&l.path)) {
            let file = by_path[license.path.as_str()];
            (license.parser, license.size_bytes, license.modified_at) =
                (LICENSE_PARSER, file.size_bytes, file.modified_at);
        }
        if let Some(package) = pack
            .package
            .as_mut()
            .filter(|p| !unread_packages.contains(&p.path))
        {
            let file = by_path[package.path.as_str()];
            (package.parser, package.size_bytes, package.modified_at) =
                (PACKAGE_PARSER, file.size_bytes, file.modified_at);
        }
    }
    let structure = structure;

    let mut written = apply_folders(pool, &structure.folders).await?
        + apply_roles(pool, &files, &structure.roles).await?
        + apply_render_sizes(pool, &by_path, &sizes).await?;
    // A union follows from the `group_id` writes counted next, so it isn't counted itself.
    let unioned = apply_unions(pool, &files, &structure.groups).await?;
    written += apply_groups(pool, &files, &structure.groups).await?
        + apply_bundled_previews(pool, &files, &structure.bundled_previews).await?
        + apply_previews(pool, &files, &structure).await?;
    let grouped = structure.groups.iter().flatten().count();
    let mains = structure
        .groups
        .iter()
        .enumerate()
        .filter(|(i, main)| **main == Some(*i))
        .count();
    let too_small = structure
        .roles
        .iter()
        .zip(&structure.render_sizes)
        .filter(|(role, size)| **role == Some(SupportRole::ModelPreview) && !fits(**size))
        .count();
    tracing::info!(
        target: "structure",
        "Structure pass: {} files, {} folders, {} packs, {} license files read, {} package files read, {} package files ignored, {} support files, {} groups of {} files, {} groups unioned, {} bundled previews, {} render headers read, {} renders too small, {} rows written in {:?}",
        files.len(),
        structure.folders.len(),
        structure.folders.values().filter(|f| f.is_pack).count(),
        reads,
        package_reads,
        packages_ignored,
        structure.roles.iter().flatten().count(),
        mains,
        grouped,
        unioned,
        structure.bundled_previews.iter().flatten().count(),
        render_reads,
        too_small,
        written,
        started.elapsed()
    );
    Ok(PassRun {
        written,
        render_reads,
    })
}

/// The `library_meta` key set while a structure pass is owed: a command's pass that couldn't take
/// the advisory lock, or a library open that couldn't. Every pass clears it as it starts.
const PENDING_KEY: &str = "structure_pending";
/// `PENDING_KEY`'s value after a failed pass: still owed to the next entry point, but not to the
/// release of the holder whose pass just failed.
const FAILED: &str = "failed";
/// How long a command's pass waits for another holder's advisory lock before it leaves the pass
/// pending (`rebuild_library`).
const COMMAND_WAIT: Duration = Duration::from_secs(5);
/// How often a command's follow-up task tries the locks again.
const FOLLOW_UP_RETRY: Duration = Duration::from_secs(2);

/// Leaves a structure pass pending on the library DB at `pool`, for the advisory lock's holder to
/// run before it releases, or the next follow-up task, index run or open.
pub(crate) async fn mark_pending(pool: &Pool<Sqlite>) {
    let marked = sqlx::query(
        "INSERT INTO library_meta (key, value) VALUES (?, '1')
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(PENDING_KEY)
    .execute(pool)
    .await;
    if let Err(e) = marked {
        tracing::error!(target: "structure", "Could not leave a structure pass pending: {e}");
    }
}

/// Whether a structure pass is pending on the library DB at `pool`. An unreadable flag counts as
/// set: an extra pass costs a read, a lost one leaves the structure stale.
pub(crate) async fn is_pending(pool: &Pool<Sqlite>) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM library_meta WHERE key = ?")
        .bind(PENDING_KEY)
        .fetch_optional(pool)
        .await
        .map_or(true, |found| found.is_some())
}

/// Whether a holder's release owes the library DB at `pool` a pass: one is pending, and not
/// because the holder's own pass just failed. An unreadable flag counts as owed, like `is_pending`.
pub(crate) async fn owed_to_release(pool: &Pool<Sqlite>) -> bool {
    sqlx::query_scalar::<_, String>("SELECT value FROM library_meta WHERE key = ?")
        .bind(PENDING_KEY)
        .fetch_optional(pool)
        .await
        .map_or(true, |value| value.is_some_and(|v| v != FAILED))
}

/// Reruns the pass for `library`, for a command that changed its paths. It takes the library's
/// `index_lock`, so it waits for any index run of this app, then its advisory lock, waiting up to
/// 5 s for another holder, so it never runs between a pack import's swap and its commit on any
/// machine. Holding both, it runs swap recovery, the pass, and the release. A failed pass is
/// logged, not returned: the change itself went through, and the next index run derives the
/// structure again.
///
/// While another holder keeps the advisory lock past the wait, the pass is late, never lost: it
/// is left pending (`structure_pending`) and the command returns. The library's one follow-up
/// task (`Database::follow_ups`) runs it once both locks free, unless the holder's release, or the
/// next index run or open, ran it first, and announces it on `Database::late_passes`. A failed
/// pass leaves it pending, unannounced.
pub async fn rebuild_library(db: &Database, library: &LibraryHandle) {
    let lock = db.index_lock(&library.id);
    let index_guard = lock.lock().await;
    if let Some(advisory) = IndexLock::acquire_within(&library.root_path, COMMAND_WAIT).await {
        locked_pass(library, &index_guard, advisory, true).await;
        return;
    }
    tracing::info!(
        target: "structure",
        "Another holder keeps the advisory lock of library {}: its structure pass runs later",
        library.id
    );
    mark_pending(&library.pool).await;
    let follow_ups = db.follow_ups.clone();
    // A follow-up task already waiting runs this pass too: it can't be mid-pass while this
    // command holds `index_lock`, and it removes itself under that lock.
    if !follow_ups
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(library.id.clone())
    {
        return;
    }
    drop(index_guard);
    let (library, late) = (library.clone(), db.late_passes.clone());
    let done = {
        let id = library.id.clone();
        move || {
            let mut follow_ups = follow_ups.lock().unwrap_or_else(|e| e.into_inner());
            follow_ups.remove(&id);
        }
    };
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(FOLLOW_UP_RETRY).await;
            // Offline: its next open or index run runs the pass.
            if !library.root_path.exists() {
                done();
                return;
            }
            let index_guard = lock.lock().await;
            if let Some(advisory) = IndexLock::try_acquire(&library.root_path).await {
                // The holder's release may have run it already.
                let pending = is_pending(&library.pool).await;
                let ran = locked_pass(&library, &index_guard, advisory, pending).await;
                done();
                if ran {
                    let _ = late.send(library.id.clone());
                }
                return;
            }
        }
    });
}

/// A locking entry point's work once it holds both locks: swap recovery, the pass when `pass` is
/// set or recovery changed anything (it leaves its pass to its caller), then the release, which
/// runs a pass left pending meanwhile. False when the pass failed.
pub(crate) async fn locked_pass(
    library: &LibraryHandle,
    index_guard: &tokio::sync::MutexGuard<'_, ()>,
    advisory: IndexLock,
    pass: bool,
) -> bool {
    let (pool, root) = (&library.pool, library.root_path.as_path());
    let recovered = crate::import::recover_swaps(
        pool,
        root,
        crate::import::Recovery::Entry,
        index_guard,
        &advisory,
    )
    .await;
    let ran = !(pass || recovered) || log_failure(library, rebuild(pool, root).await);
    advisory.release(pool, root).await;
    ran
}

/// The structure pass for a caller that holds `library`'s `index_lock` and advisory lock, passed
/// as proof: it never locks either again.
pub async fn rebuild_library_locked(
    db: &Database,
    library: &LibraryHandle,
    index_guard: &tokio::sync::MutexGuard<'_, ()>,
    _advisory: &IndexLock,
) {
    debug_assert!(std::ptr::eq(
        tokio::sync::MutexGuard::mutex(index_guard),
        &*db.index_lock(&library.id)
    ));
    log_failure(library, rebuild(&library.pool, &library.root_path).await);
}

/// Logs a failed pass. True when it succeeded.
fn log_failure(library: &LibraryHandle, pass: sqlx::Result<usize>) -> bool {
    if let Err(e) = &pass {
        tracing::error!(target: "structure", "Structure pass failed for library {}: {e}", library.id);
    }
    pass.is_ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::memory_library_pool;

    /// A library root that doesn't exist, for passes that read no license file.
    pub(crate) fn unmounted() -> &'static Path {
        Path::new("/opendam-test-library-not-mounted")
    }

    /// The structure of `paths` when every file is 1 byte and no license file says anything.
    fn derive<'a>(paths: impl IntoIterator<Item = &'a str>) -> Structure {
        derive_with(paths, &Overrides::new())
    }

    /// `derive` with your `overrides`.
    fn derive_with<'a>(
        paths: impl IntoIterator<Item = &'a str>,
        overrides: &Overrides,
    ) -> Structure {
        super::derive(
            paths.into_iter().map(|p| (p, 1)),
            overrides,
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta::default(),
            |_| None,
        )
    }

    fn folder(parent_path: Option<&str>, name: &str, item_count: i64, hidden_count: i64) -> Folder {
        Folder {
            parent_path: parent_path.map(str::to_string),
            name: name.to_string(),
            is_pack: false,
            item_count,
            hidden_count,
            split_groups: 0,
            pack: None,
        }
    }

    fn split(folder: Folder, split_groups: i64) -> Folder {
        Folder {
            split_groups,
            ..folder
        }
    }

    /// `folder` as a pack named after its folder, with `cover`, `license` and the files of
    /// `kinds`, 1 byte each, and no gallery.
    fn pack(
        folder: Folder,
        cover: Option<&str>,
        license: Option<&str>,
        kinds: &[(&str, i64)],
    ) -> Folder {
        Folder {
            is_pack: true,
            pack: Some(PackInfo {
                name: folder.name.clone(),
                cover: cover.map(str::to_string),
                gallery: Vec::new(),
                license: license.map(|path| LicenseFile {
                    path: path.to_string(),
                    text: LicenseText::default(),
                    parser: 0,
                    size_bytes: 0,
                    modified_at: 0,
                }),
                kinds: kinds.iter().map(|(k, n)| (k.to_string(), *n)).collect(),
                size_bytes: kinds.iter().map(|(_, n)| n).sum(),
                package: None,
            }),
            ..folder
        }
    }

    /// The pack info of `path` in `structure`.
    fn info<'s>(structure: &'s Structure, path: &str) -> &'s PackInfo {
        structure.folders[path].pack.as_ref().expect("a pack")
    }

    /// The packs of `structure`, by path.
    fn packs(structure: &Structure) -> Vec<&str> {
        structure
            .folders
            .iter()
            .filter(|(_, f)| f.is_pack)
            .map(|(path, _)| path.as_str())
            .collect()
    }

    /// Each support file of `paths` with its role, in input order.
    fn hidden<'a>(paths: &[&'a str]) -> Vec<(&'a str, &'static str)> {
        let structure = derive(paths.iter().copied());
        paths
            .iter()
            .zip(&structure.roles)
            .filter_map(|(path, role)| role.map(|r| (*path, r.as_str())))
            .collect()
    }

    /// A Kenney-like layout: two kits in one category, one sharing the other's name as a prefix
    /// and one shipping a model in two formats, a file at the root and a file directly in a
    /// category.
    const KENNEY: [&str; 7] = [
        "3D assets/Platformer Kit/License.txt",
        "3D assets/Platformer Kit/Models/GLB format/block.glb",
        "3D assets/Platformer Kit/Models/OBJ format/block.obj",
        "3D assets/Platformer Kit 2/crate.glb",
        "3D assets/index.md",
        "2D assets/UI Pack/PNG/button.png",
        "Readme.txt",
    ];

    #[test]
    fn every_folder_counts_the_visible_and_the_support_files_below_it() {
        let structure = derive(KENNEY);
        // `block.glb` and `block.obj` are one item, counted once in each folder above them.
        let expected = BTreeMap::from(
            [
                ("", folder(None, "", 5, 1)),
                ("2D assets", folder(Some(""), "2D assets", 1, 0)),
                (
                    "2D assets/UI Pack",
                    folder(Some("2D assets"), "UI Pack", 1, 0),
                ),
                (
                    "2D assets/UI Pack/PNG",
                    folder(Some("2D assets/UI Pack"), "PNG", 1, 0),
                ),
                ("3D assets", folder(Some(""), "3D assets", 3, 1)),
                (
                    "3D assets/Platformer Kit",
                    pack(
                        folder(Some("3D assets"), "Platformer Kit", 1, 1),
                        Some("3D assets/Platformer Kit/Models/GLB format/block.glb"),
                        Some("3D assets/Platformer Kit/License.txt"),
                        &[("3d_model", 2), ("document", 1)],
                    ),
                ),
                (
                    "3D assets/Platformer Kit 2",
                    folder(Some("3D assets"), "Platformer Kit 2", 1, 0),
                ),
                (
                    "3D assets/Platformer Kit/Models",
                    folder(Some("3D assets/Platformer Kit"), "Models", 1, 0),
                ),
                (
                    "3D assets/Platformer Kit/Models/GLB format",
                    folder(Some("3D assets/Platformer Kit/Models"), "GLB format", 1, 0),
                ),
                (
                    "3D assets/Platformer Kit/Models/OBJ format",
                    split(
                        folder(Some("3D assets/Platformer Kit/Models"), "OBJ format", 1, 0),
                        1,
                    ),
                ),
            ]
            .map(|(path, f)| (path.to_string(), f)),
        );
        assert_eq!(structure.folders, expected);
        assert_eq!(
            hidden(&KENNEY),
            [("3D assets/Platformer Kit/License.txt", "doc")]
        );
    }

    #[test]
    fn a_library_with_no_files_has_only_its_root() {
        let structure = derive([]);
        assert_eq!(
            structure.folders,
            BTreeMap::from([(String::new(), folder(None, "", 0, 0))])
        );
        assert!(structure.roles.is_empty());
    }

    #[test]
    fn files_only_at_the_root_make_no_folders() {
        assert_eq!(
            derive(["a.png", "b.glb"]).folders,
            BTreeMap::from([(String::new(), folder(None, "", 2, 0))])
        );
    }

    #[test]
    fn the_order_of_the_paths_does_not_matter() {
        let mut reversed = KENNEY;
        reversed.reverse();
        let mut roles = derive(KENNEY).roles;
        roles.reverse();
        let last = KENNEY.len() - 1;
        let mut groups: Vec<Option<usize>> = derive(KENNEY)
            .groups
            .into_iter()
            .map(|main| main.map(|m| last - m))
            .collect();
        groups.reverse();
        let mut bundled_previews: Vec<Option<usize>> = derive(KENNEY)
            .bundled_previews
            .into_iter()
            .map(|render| render.map(|r| last - r))
            .collect();
        bundled_previews.reverse();
        assert_eq!(
            derive(reversed),
            Structure {
                roles,
                groups,
                bundled_previews,
                ..derive(KENNEY)
            }
        );
    }

    /// A Kenney 3D kit: markers at its root, models in format folders, renders in `Previews/`.
    const KENNEY_3D_KIT: [&str; 9] = [
        "3D assets/Car Kit/License.txt",
        "3D assets/Car Kit/Preview.png",
        "3D assets/Car Kit/Sample.png",
        "3D assets/Car Kit/Models/GLB format/sedan.glb",
        "3D assets/Car Kit/Models/GLB format/Textures/colormap.png",
        "3D assets/Car Kit/Models/FBX format/sedan.fbx",
        "3D assets/Car Kit/Models/OBJ format/sedan.obj",
        "3D assets/Car Kit/Previews/sedan.png",
        "3D assets/Holiday Kit/License.txt",
    ];

    #[test]
    fn a_kenney_3d_kit_is_a_pack_whose_docs_covers_and_renders_are_hidden() {
        let structure = derive(KENNEY_3D_KIT);
        assert_eq!(
            packs(&structure),
            ["3D assets/Car Kit", "3D assets/Holiday Kit"]
        );
        assert_eq!(
            hidden(&KENNEY_3D_KIT),
            [
                ("3D assets/Car Kit/License.txt", "doc"),
                ("3D assets/Car Kit/Preview.png", "cover"),
                ("3D assets/Car Kit/Sample.png", "cover"),
                ("3D assets/Car Kit/Previews/sedan.png", "model_preview"),
                ("3D assets/Holiday Kit/License.txt", "doc"),
            ]
        );
        // The sedan in three formats is one item, next to the texture.
        let kit = &structure.folders["3D assets/Car Kit"];
        assert_eq!((kit.item_count, kit.hidden_count), (2, 4));
        // A pack whose only file is hidden keeps its row, with no visible item.
        let holiday = &structure.folders["3D assets/Holiday Kit"];
        assert_eq!((holiday.item_count, holiday.hidden_count), (0, 1));
    }

    /// Kenney 2D in the current style: several samples, a tilemap and tiles, and a Readme in a
    /// Construct project folder.
    const KENNEY_2D: [&str; 8] = [
        "2D assets/Pixel Platformer/License.txt",
        "2D assets/Pixel Platformer/Preview.png",
        "2D assets/Pixel Platformer/SampleA.png",
        "2D assets/Pixel Platformer/SampleB.png",
        "2D assets/Pixel Platformer/Tiles/tile_0000.png",
        "2D assets/Pixel Platformer/Tiles/Characters/tile_0000.png",
        "2D assets/Pixel Platformer/Tilemap/tilemap.png",
        "2D assets/Pixel Platformer/Construct 3/Readme.txt",
    ];

    /// Kenney 2D in the old style: PNG, spritesheet and vector folders.
    const KENNEY_2D_OLD: [&str; 6] = [
        "2D assets/Abstract Platformer/License.txt",
        "2D assets/Abstract Platformer/Preview.png",
        "2D assets/Abstract Platformer/Sample.png",
        "2D assets/Abstract Platformer/PNG/Players/Player Blue/playerBlue_walk1.png",
        "2D assets/Abstract Platformer/Spritesheet/spritesheet_complete.png",
        "2D assets/Abstract Platformer/Vector/vector_complete.svg",
    ];

    /// The UI pack: color folders, each with scale folders, and vectors.
    const UI_PACK: [&str; 7] = [
        "UI assets/UI Pack/License.txt",
        "UI assets/UI Pack/Preview.png",
        "UI assets/UI Pack/Sample.png",
        "UI assets/UI Pack/PNG/Blue/Default/button_rectangle.png",
        "UI assets/UI Pack/PNG/Blue/Double/button_rectangle.png",
        "UI assets/UI Pack/Vector/Blue/button_rectangle.svg",
        "UI assets/UI Pack/Spritesheet/blueSheet.png",
    ];

    #[test]
    fn kenney_2d_packs_in_both_styles_and_the_ui_pack_are_packs_with_hidden_covers() {
        for fixture in [&KENNEY_2D[..], &KENNEY_2D_OLD, &UI_PACK] {
            let pack_root = fixture[0].strip_suffix("/License.txt").unwrap();
            assert_eq!(packs(&derive(fixture.iter().copied())), [pack_root]);
            let expected: Vec<(&str, &str)> = fixture
                .iter()
                .filter(|p| split_dir(p).0 == pack_root)
                .map(|p| (*p, if p.ends_with(".txt") { "doc" } else { "cover" }))
                .collect();
            assert_eq!(hidden(fixture), expected, "{pack_root}");
        }
        // A Readme outside the pack's own folder and its marked folders stays visible.
        assert!(!hidden(&KENNEY_2D)
            .iter()
            .any(|(p, _)| p.ends_with("Readme.txt")));
    }

    /// `Archive/` and `Early access/` each hold a Readme above the packs inside them, and
    /// `Archive/Pre-rendered Models` has no marker.
    const CATEGORIES_WITH_A_README: [&str; 11] = [
        "Archive/Readme.txt",
        "Archive/Mini Car Kit/License.txt",
        "Archive/Mini Car Kit/Models/FBX format/carSedan.fbx",
        "Archive/Onscreen Controls/License.txt",
        "Archive/Onscreen Controls/Sprites/button.png",
        "Archive/Pre-rendered Models/Isometric/car_NE.png",
        "Early access/Readme.txt",
        "Early access/Medieval Weapons/License.txt",
        "Early access/Medieval Weapons/Models/GLB format/sword.glb",
        "Early access/Racing Kit/License.txt",
        "Early access/Racing Kit/Previews/racer-red.png",
    ];

    #[test]
    fn a_readme_marks_no_pack_so_a_category_holding_one_keeps_its_packs() {
        let structure = derive(CATEGORIES_WITH_A_README);
        assert_eq!(
            packs(&structure),
            [
                "Archive/Mini Car Kit",
                "Archive/Onscreen Controls",
                "Archive/Pre-rendered Models",
                "Early access/Medieval Weapons",
                "Early access/Racing Kit",
            ]
        );
        // The category Readmes are outside every pack, so they stay visible.
        let hidden = hidden(&CATEGORIES_WITH_A_README);
        assert!(!hidden.iter().any(|(p, _)| p.ends_with("Readme.txt")));
        assert_eq!(hidden.len(), 4);
    }

    /// Holiday Pack 2016: markers at its root, and a Readme in each of two inner folders.
    const HOLIDAY_PACK: [&str; 9] = [
        "2D assets/Holiday Pack 2016/License.txt",
        "2D assets/Holiday Pack 2016/Preview.png",
        "2D assets/Holiday Pack 2016/Sample.png",
        "2D assets/Holiday Pack 2016/PNG/RTS pack/Default size/tree.png",
        "2D assets/Holiday Pack 2016/PNG/RTS pack/Retina/tree.png",
        "2D assets/Holiday Pack 2016/Spritesheet/Readme.txt",
        "2D assets/Holiday Pack 2016/Spritesheet/sheet.png",
        "2D assets/Holiday Pack 2016/Tilesheet/Readme.txt",
        "2D assets/Holiday Pack 2016/Tilesheet/tiles.png",
    ];

    #[test]
    fn inner_readmes_do_not_split_a_pack() {
        assert_eq!(
            packs(&derive(HOLIDAY_PACK)),
            ["2D assets/Holiday Pack 2016"]
        );
        assert_eq!(hidden(&HOLIDAY_PACK).len(), 3);
    }

    #[test]
    fn a_marked_folder_inside_a_pack_is_no_pack_but_hides_its_support_files() {
        let paths = [
            "Other/Construct samples 2/License.txt",
            "Other/Construct samples 2/Sources/Preview.png",
            "Other/Construct samples 2/Sources/fishGame.txt",
            "Other/Construct samples 2/Sources/fishGame.c3p.png",
        ];
        assert_eq!(packs(&derive(paths)), ["Other/Construct samples 2"]);
        assert_eq!(
            hidden(&paths),
            [
                ("Other/Construct samples 2/License.txt", "doc"),
                ("Other/Construct samples 2/Sources/Preview.png", "cover"),
                ("Other/Construct samples 2/Sources/fishGame.txt", "doc"),
            ]
        );
    }

    #[test]
    fn markers_match_docs_and_images_by_the_start_of_the_stem_ignoring_case() {
        for marker in [
            "LICENSE.md",
            "licence.pdf",
            "License (CC0).txt",
            "preview_large.jpg",
            "Sample2.svg",
        ] {
            let path = format!("kits/kit/{marker}");
            assert_eq!(packs(&derive([path.as_str()])), ["kits/kit"], "{marker}");
        }
        for not_marker in [
            "Readme.txt",
            "license.glb",
            "preview.fbx",
            "my_license.txt",
            "Previews/x.png",
        ] {
            let path = format!("kits/kit/{not_marker}");
            assert_eq!(
                packs(&derive([path.as_str()])),
                [] as [&str; 0],
                "{not_marker}"
            );
        }
    }

    #[test]
    fn the_outermost_marked_folder_is_the_pack() {
        let paths = [
            "kit/License.txt",
            "kit/Sprites/License.txt",
            "kit/Sprites/a.png",
        ];
        assert_eq!(packs(&derive(paths)), ["kit"]);
    }

    #[test]
    fn a_library_that_is_one_pack_has_its_root_as_the_pack() {
        let paths = ["License.txt", "Preview.png", "Models/rock.glb"];
        let structure = derive(paths);
        assert_eq!(packs(&structure), [""]);
        assert_eq!(
            hidden(&paths),
            [("License.txt", "doc"), ("Preview.png", "cover")]
        );
    }

    /// A Synty-like store export with no markers, next to two packs that have them.
    const STORE_EXPORT: [&str; 6] = [
        "Store/Nature Kit/License.txt",
        "Store/Nature Kit/tree.glb",
        "Store/Space Kit/License.txt",
        "Store/Space Kit/rocket.glb",
        "Store/POLYGON_Fantasy/Models/SM_Bld_House_01.fbx",
        "Store/POLYGON_Fantasy/Textures/PolygonFantasy_Texture_01.png",
    ];

    #[test]
    fn the_sibling_rule_makes_a_folder_without_markers_a_pack() {
        assert_eq!(
            packs(&derive(STORE_EXPORT)),
            [
                "Store/Nature Kit",
                "Store/POLYGON_Fantasy",
                "Store/Space Kit"
            ]
        );
    }

    #[test]
    fn the_sibling_rule_needs_two_packs_that_are_more_than_half_the_folders() {
        // One pack of two folders
        let one = ["a/Kit/License.txt", "a/Other/x.glb"];
        assert_eq!(packs(&derive(one)), ["a/Kit"]);
        // Two packs of four folders: half is not enough.
        let half = [
            "a/K1/License.txt",
            "a/K2/License.txt",
            "a/X/x.glb",
            "a/Y/y.glb",
        ];
        assert_eq!(packs(&derive(half)), ["a/K1", "a/K2"]);
    }

    #[test]
    fn the_sibling_rule_skips_folders_inside_a_pack_and_folders_holding_one() {
        let inside = [
            "kit/License.txt",
            "kit/A/License.txt",
            "kit/B/Preview.png",
            "kit/C/c.glb",
        ];
        assert_eq!(packs(&derive(inside)), ["kit"]);
        let holding = [
            "Store/K1/License.txt",
            "Store/K2/License.txt",
            "Store/Bundle/K3/License.txt",
            "Store/Bundle/K3/a.glb",
        ];
        assert_eq!(
            packs(&derive(holding)),
            ["Store/Bundle/K3", "Store/K1", "Store/K2"]
        );
    }

    #[test]
    fn a_category_whose_only_folder_is_not_a_pack_stays_unmarked() {
        // `Goodies/Wallpapers` is no pack, and neither is `Goodies`, whose docs stay visible.
        let paths = [
            "Goodies/Thanks.txt",
            "Goodies/kenneyPapercraft.pdf",
            "Goodies/Wallpapers/wallpaperCabin.jpg",
        ];
        assert_eq!(packs(&derive(paths)), [] as [&str; 0]);
        assert!(hidden(&paths).is_empty());
    }

    /// Overrides that give each folder of `marks` its mark.
    fn marks(marks: &[(&str, PackMark)]) -> Overrides {
        marks
            .iter()
            .map(|(path, mark)| {
                let edit = PackOverride {
                    mark: Some(*mark),
                    ..PackOverride::default()
                };
                (path.to_string(), edit)
            })
            .collect()
    }

    /// The support files of `structure` over `paths`, with their roles.
    fn roles_of<'a>(structure: &Structure, paths: &[&'a str]) -> Vec<(&'a str, &'static str)> {
        paths
            .iter()
            .zip(&structure.roles)
            .filter_map(|(path, role)| role.map(|r| (*path, r.as_str())))
            .collect()
    }

    #[test]
    fn mark_as_pack_makes_a_pack_of_any_folder_even_inside_a_pack() {
        let paths = [
            "kit/License.txt",
            "kit/Extra/License.txt",
            "kit/Extra/a.png",
            "kit/Other/b.png",
            "Synty/Props/crate.fbx",
            "Synty/Props/Preview.png",
        ];
        assert_eq!(packs(&derive(paths)), ["Synty/Props", "kit"]);
        let overrides = marks(&[
            ("kit/Extra", PackMark::Pack),
            ("Synty", PackMark::Pack),
            // A folder holding no file does nothing.
            ("gone", PackMark::Pack),
        ]);
        let structure = derive_with(paths, &overrides);
        // `Synty/Props`, marked by its preview, stays a pack inside the one you marked.
        assert_eq!(
            packs(&structure),
            ["Synty", "Synty/Props", "kit", "kit/Extra"]
        );
        assert!(!structure.folders.contains_key("gone"));
        // The nested pack has its own info, and the outer one still counts its files.
        assert_eq!(
            info(&structure, "kit/Extra").cover.as_deref(),
            Some("kit/Extra/a.png")
        );
        assert_eq!(
            info(&structure, "kit").cover.as_deref(),
            Some("kit/Other/b.png")
        );
        assert_eq!(info(&structure, "kit").kinds.values().sum::<i64>(), 4);
        let hidden = [
            ("kit/License.txt", "doc"),
            ("kit/Extra/License.txt", "doc"),
            ("Synty/Props/Preview.png", "cover"),
        ];
        assert_eq!(roles_of(&structure, &paths), hidden);
        // "Not a pack" on the inner one leaves `Synty` alone, and its preview hidden inside it.
        let synty = derive_with(
            paths,
            &marks(&[
                ("Synty", PackMark::Pack),
                ("Synty/Props", PackMark::NotPack),
            ]),
        );
        assert_eq!(packs(&synty), ["Synty", "kit"]);
        assert_eq!(roles_of(&synty, &paths), hidden);
    }

    #[test]
    fn not_a_pack_removes_a_detection_and_frees_the_packs_inside_it() {
        // A category with its own license swallows the packs inside it.
        let paths = [
            "Category/License.txt",
            "Category/A/License.txt",
            "Category/A/a.glb",
            "Category/B/Preview.png",
            "Category/B/b.glb",
            "Category/C/c.glb",
        ];
        assert_eq!(packs(&derive(paths)), ["Category"]);
        let structure = derive_with(paths, &marks(&[("Category", PackMark::NotPack)]));
        // `A` and `B` are marked, and the sibling rule adds `C`.
        assert_eq!(
            packs(&structure),
            ["Category/A", "Category/B", "Category/C"]
        );
        // The category's license is no pack's support file any more.
        assert_eq!(
            roles_of(&structure, &paths),
            [
                ("Category/A/License.txt", "doc"),
                ("Category/B/Preview.png", "cover")
            ]
        );
        assert_eq!(structure.folders["Category"].pack, None);
        // A pack the sibling rule detects goes too, and so does a root pack.
        let structure = derive_with(
            paths,
            &marks(&[
                ("Category", PackMark::NotPack),
                ("Category/C", PackMark::NotPack),
            ]),
        );
        assert_eq!(packs(&structure), ["Category/A", "Category/B"]);
        let root = ["License.txt", "rock.png"];
        assert_eq!(packs(&derive(root)), [""]);
        assert_eq!(
            packs(&derive_with(root, &marks(&[("", PackMark::NotPack)]))),
            [] as [&str; 0]
        );
    }

    #[test]
    fn a_cover_is_an_image_inside_its_pack() {
        for (pack, path, allowed) in [
            ("kit", "kit/Preview.png", true),
            ("kit", "kit/Models/Textures/colormap.PNG", true),
            ("kit", "kit/Renders/car.webp", true),
            // The library root as one pack holds every file.
            ("", "rock.png", true),
            ("kit", "kit/License.txt", false),
            ("kit", "kit/Models/car.glb", false),
            ("kit", "other/Preview.png", false),
            // A folder sharing the pack's name as a prefix is outside it.
            ("kit", "kit 2/Preview.png", false),
            ("kit", "kit2/Preview.png", false),
        ] {
            assert_eq!(cover_allowed(pack, path), allowed, "{pack}: {path}");
        }
    }

    #[test]
    fn your_name_and_cover_win_while_the_cover_is_an_image_in_the_pack() {
        let edit = |name: &str, cover: &str| PackOverride {
            name: Some(name.into()),
            cover_path: Some(cover.into()),
            ..PackOverride::default()
        };
        let car = "3D assets/Car Kit";
        let derived = |edit: PackOverride| {
            let overrides = Overrides::from([(car.to_string(), edit)]);
            let structure = super::derive(
                KENNEY_3D_KIT.map(|p| (p, 1)),
                &overrides,
                &UnityMaterials::new(),
                |_| kenney("Car Kit Deluxe", LicenseKind::Cc0),
                |_| PackageMeta::default(),
                |_| None,
            );
            let info = info(&structure, car);
            (info.name.clone(), info.cover.clone().unwrap())
        };
        let render = "3D assets/Car Kit/Previews/sedan.png";
        assert_eq!(
            derived(edit("My cars", render)),
            ("My cars".into(), render.into())
        );
        // An empty name, a cover that is gone, outside the pack or no image: the pass's own.
        let detected = ("Car Kit Deluxe".to_string(), format!("{car}/Preview.png"));
        for cover in [
            "3D assets/Car Kit/gone.png",
            "3D assets/Holiday Kit/License.txt",
            "3D assets/Car Kit/Models/GLB format/sedan.glb",
        ] {
            assert_eq!(derived(edit("", cover)), detected, "{cover}");
        }
        // The edit reaches no other pack.
        let overrides = Overrides::from([(car.to_string(), edit("My cars", render))]);
        let structure = derive_with(KENNEY_3D_KIT, &overrides);
        assert_eq!(
            info(&structure, "3D assets/Holiday Kit").name,
            "Holiday Kit"
        );
    }

    /// Each grouped file of `paths` with its main item, in input order.
    fn grouped<'a>(paths: &[&'a str]) -> Vec<(&'a str, &'a str)> {
        derive(paths.iter().copied())
            .groups
            .iter()
            .enumerate()
            .filter_map(|(i, main)| main.map(|m| (paths[i], paths[m])))
            .collect()
    }

    /// The groups of `paths` as their files, each main item first and the rest in input order.
    fn groups_of<'a>(paths: &[&'a str]) -> Vec<Vec<&'a str>> {
        let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (file, main) in grouped(paths) {
            let files = groups.entry(main).or_insert_with(|| vec![main]);
            if file != main {
                files.push(file);
            }
        }
        groups.into_values().collect()
    }

    #[test]
    fn a_kenney_kit_model_is_one_glb_item_and_so_are_its_texture_copies() {
        let paths = [
            "3D assets/Car Kit/License.txt",
            "3D assets/Car Kit/Models/FBX format/sedan.fbx",
            "3D assets/Car Kit/Models/FBX format/Textures/colormap.png",
            "3D assets/Car Kit/Models/GLB format/sedan.glb",
            "3D assets/Car Kit/Models/GLB format/sedan-sports.glb",
            "3D assets/Car Kit/Models/GLB format/Textures/colormap.png",
            "3D assets/Car Kit/Models/OBJ format/sedan.obj",
            "3D assets/Car Kit/Models/OBJ format/sedan-sports.obj",
            "3D assets/Car Kit/Models/OBJ format/Textures/colormap.png",
            "3D assets/Car Kit/Previews/sedan.png",
        ];
        assert_eq!(
            groups_of(&paths),
            [
                vec![
                    "3D assets/Car Kit/Models/GLB format/Textures/colormap.png",
                    "3D assets/Car Kit/Models/FBX format/Textures/colormap.png",
                    "3D assets/Car Kit/Models/OBJ format/Textures/colormap.png",
                ],
                vec![
                    "3D assets/Car Kit/Models/GLB format/sedan-sports.glb",
                    "3D assets/Car Kit/Models/OBJ format/sedan-sports.obj",
                ],
                vec![
                    "3D assets/Car Kit/Models/GLB format/sedan.glb",
                    "3D assets/Car Kit/Models/FBX format/sedan.fbx",
                    "3D assets/Car Kit/Models/OBJ format/sedan.obj",
                ],
            ]
        );

        // Every format folder counts every model it holds a copy of, and `Models` counts each
        // model and the texture once. The render is the sedan's hidden bundled preview.
        let structure = derive(paths);
        let count = |path: &str| structure.folders[path].item_count;
        assert_eq!(count("3D assets/Car Kit/Models/GLB format"), 3);
        assert_eq!(count("3D assets/Car Kit/Models/OBJ format"), 3);
        assert_eq!(count("3D assets/Car Kit/Models/FBX format"), 2);
        assert_eq!(count("3D assets/Car Kit/Models/FBX format/Textures"), 1);
        assert_eq!(count("3D assets/Car Kit/Models"), 3);
        assert_eq!(count("3D assets/Car Kit"), 3);
        assert_eq!(count(""), 3);
        // Only the folders holding a member without its main item split groups.
        let split: Vec<(&str, i64)> = structure
            .folders
            .iter()
            .filter(|(_, f)| f.split_groups > 0)
            .map(|(path, f)| (path.as_str(), f.split_groups))
            .collect();
        assert_eq!(
            split,
            [
                ("3D assets/Car Kit/Models/FBX format", 2),
                ("3D assets/Car Kit/Models/FBX format/Textures", 1),
                ("3D assets/Car Kit/Models/OBJ format", 3),
                ("3D assets/Car Kit/Models/OBJ format/Textures", 1),
            ]
        );
    }

    #[test]
    fn quaternius_models_group_across_their_per_format_folders() {
        let paths = [
            "Ultimate Spaceships/Bob/Blend/Bob.blend",
            "Ultimate Spaceships/Bob/FBX/Bob.fbx",
            "Ultimate Spaceships/Bob/OBJ/Bob.obj",
            "Ultimate Spaceships/Bob/glTF/Bob.gltf",
            "Ultimate Spaceships/Bob/Textures/Bob_Blue.png",
            "Ultimate Spaceships/Spitfire/FBX/Spitfire.fbx",
            "Ultimate Spaceships/Spitfire/glTF/Spitfire.gltf",
        ];
        assert_eq!(
            groups_of(&paths),
            [
                vec![
                    "Ultimate Spaceships/Bob/glTF/Bob.gltf",
                    "Ultimate Spaceships/Bob/Blend/Bob.blend",
                    "Ultimate Spaceships/Bob/FBX/Bob.fbx",
                    "Ultimate Spaceships/Bob/OBJ/Bob.obj",
                ],
                vec![
                    "Ultimate Spaceships/Spitfire/glTF/Spitfire.gltf",
                    "Ultimate Spaceships/Spitfire/FBX/Spitfire.fbx",
                ],
            ]
        );
    }

    #[test]
    fn kaykit_groups_its_gltf_and_unity_fbx_folders_and_their_textures() {
        let paths = [
            "KayKit City Builder Bits/Assets/fbx(unity)/building_A.fbx",
            "KayKit City Builder Bits/Assets/fbx(unity)/citybits_texture.png",
            "KayKit City Builder Bits/Assets/gltf/building_A.gltf",
            "KayKit City Builder Bits/Assets/gltf/citybits_texture.png",
            "KayKit City Builder Bits/Assets/obj/building_A.obj",
            "KayKit City Builder Bits/Assets/obj/citybits_texture.png",
            "KayKit City Builder Bits/Assets/FBX (Unity)/car_taxi.fbx",
            "KayKit City Builder Bits/Assets/gltf/car_taxi.gltf",
        ];
        assert_eq!(
            groups_of(&paths),
            [
                vec![
                    "KayKit City Builder Bits/Assets/gltf/building_A.gltf",
                    "KayKit City Builder Bits/Assets/fbx(unity)/building_A.fbx",
                    "KayKit City Builder Bits/Assets/obj/building_A.obj",
                ],
                vec![
                    "KayKit City Builder Bits/Assets/gltf/car_taxi.gltf",
                    "KayKit City Builder Bits/Assets/FBX (Unity)/car_taxi.fbx",
                ],
                vec![
                    "KayKit City Builder Bits/Assets/gltf/citybits_texture.png",
                    "KayKit City Builder Bits/Assets/fbx(unity)/citybits_texture.png",
                    "KayKit City Builder Bits/Assets/obj/citybits_texture.png",
                ],
            ]
        );
    }

    #[test]
    fn a_poly_haven_asset_groups_its_formats_side_by_side_but_not_its_maps() {
        let paths = [
            "Poly Haven/wooden_table_02/wooden_table_02_1k.blend",
            "Poly Haven/wooden_table_02/wooden_table_02_1k.fbx",
            "Poly Haven/wooden_table_02/wooden_table_02_1k.gltf",
            "Poly Haven/wooden_table_02/textures/wooden_table_02_diff_1k.jpg",
            "Poly Haven/wooden_table_02/textures/wooden_table_02_nor_gl_1k.jpg",
            "Poly Haven/wooden_table_02/wooden_table_02_1k.png",
        ];
        assert_eq!(
            groups_of(&paths),
            [vec![
                "Poly Haven/wooden_table_02/wooden_table_02_1k.gltf",
                "Poly Haven/wooden_table_02/wooden_table_02_1k.blend",
                "Poly Haven/wooden_table_02/wooden_table_02_1k.fbx",
            ]]
        );
    }

    #[test]
    fn glb_copies_in_a_gltf_folder_lead_their_groups_and_ties_break_by_path() {
        // Retro Fantasy Kit's `GLTF format/` holds `.glb` files.
        let retro = [
            "3D assets/Retro Fantasy Kit/Models/FBX format/wall.fbx",
            "3D assets/Retro Fantasy Kit/Models/GLTF format/wall.glb",
            "3D assets/Retro Fantasy Kit/Models/OBJ format/wall.obj",
        ];
        assert_eq!(
            grouped(&retro)
                .iter()
                .map(|(_, main)| *main)
                .collect::<Vec<_>>(),
            [retro[1]; 3]
        );
        // Two `.glb` copies: the path that sorts first ignoring case leads.
        let tied = [
            "kit/gltf format/wall.glb",
            "kit/GLB format/wall.glb",
            "kit/OBJ format/wall.obj",
        ];
        assert_eq!(
            grouped(&tied)
                .iter()
                .map(|(_, main)| *main)
                .collect::<Vec<_>>(),
            [tied[1]; 3]
        );
    }

    #[test]
    fn files_group_only_when_their_names_and_folders_match_once_format_folders_are_removed() {
        let paths = [
            // Different stems, or a different folder once the format folder is taken out
            "kit/Models/GLB format/rock.glb",
            "kit/Models/GLB format/rock_large.glb",
            "kit/Other/FBX format/rock.fbx",
            // Images with one stem but outside format folders, and a texture and a model
            // sharing a stem
            "kit/Tiles/tile_0000.png",
            "kit/Tiles/Characters/tile_0000.png",
            "kit/Models/GLB format/crate.glb",
            "kit/Models/GLB format/crate.png",
            // Copies under format folders with different extensions
            "kit/Models/GLB format/Textures/colormap.png",
            "kit/Models/OBJ format/Textures/colormap.jpg",
            // A folder named like a format, but not a format folder
            "kit/GLB stuff/tree.glb",
            "kit/tree.obj",
        ];
        assert_eq!(grouped(&paths), []);
    }

    #[test]
    fn format_folder_names_ignore_case_and_a_format_or_files_suffix() {
        for name in [
            "GLB format",
            "glTF",
            "FBX files",
            "fbx(unity)",
            "FBX (Unity)",
            "Blend",
            "dae format",
            "STL",
            "3ds",
            "USD",
            "usdz files",
            "PLY format",
            "OBJ",
        ] {
            assert!(format_folder(name).is_some(), "{name}");
        }
        for name in [
            "Models",
            "GLB formats",
            "fbx unity",
            "Source",
            "glb-format",
            "PNG",
        ] {
            assert!(format_folder(name).is_none(), "{name}");
        }
    }

    #[test]
    fn split_lod_takes_a_final_lod_suffix_in_any_case() {
        assert_eq!(split_lod("Rock_LOD1"), Some(("Rock", 1)));
        assert_eq!(split_lod("rock_lod0"), Some(("rock", 0)));
        assert_eq!(split_lod("Rock_Lod12"), Some(("Rock", 12)));
        assert_eq!(split_lod("a_LOD1_LOD2"), Some(("a_LOD1", 2)));
        for stem in [
            "Rock",
            "RockLOD1",
            "Rock-LOD1",
            "Rock_LOD",
            "Rock_LOD1a",
            "Rock_LOD1.001",
            "ivy_a_lod",
            "_LOD1",
            "LOD1",
            "木_LOD",
            // The suffix's four bytes would start inside the character
            "木LOD1",
            "Rock_LOD99999999999",
        ] {
            assert_eq!(split_lod(stem), None, "{stem}");
        }
    }

    #[test]
    fn a_models_lod_files_are_one_item_led_by_the_file_with_no_suffix() {
        let paths = [
            "Meshes/SM_Walls2.glb",
            "Meshes/SM_Walls2.obj",
            "Meshes/SM_Walls2_LOD1.glb",
            "Meshes/SM_Walls2_LOD1.obj",
            "Meshes/SM_Walls2_lod2.glb",
        ];
        assert_eq!(groups_of(&paths), [paths.to_vec()]);
    }

    #[test]
    fn with_no_plain_file_lod0_leads_then_the_lowest_level_by_number() {
        let lod0 = ["a/X_LOD2.glb", "a/X_LOD0.obj", "a/x_lod1.glb"];
        assert_eq!(
            groups_of(&lod0),
            [vec!["a/X_LOD0.obj", "a/X_LOD2.glb", "a/x_lod1.glb"]]
        );
        let lowest = ["a/X_LOD10.glb", "a/X_LOD2.fbx", "a/X_LOD3.glb"];
        assert_eq!(
            groups_of(&lowest),
            [vec!["a/X_LOD2.fbx", "a/X_LOD10.glb", "a/X_LOD3.glb"]]
        );
    }

    #[test]
    fn levels_rank_before_formats_and_formats_within_a_level() {
        // No suffix beats `_LOD0` whatever the format, and a level's GLB leads its other formats
        let plain = ["a/X.obj", "a/X_LOD0.glb"];
        assert_eq!(groups_of(&plain), [plain.to_vec()]);
        let level = ["a/X_LOD1.fbx", "a/X_LOD1.glb", "a/X_LOD2.glb"];
        assert_eq!(
            groups_of(&level),
            [vec!["a/X_LOD1.glb", "a/X_LOD1.fbx", "a/X_LOD2.glb"]]
        );
    }

    #[test]
    fn a_name_with_no_separator_a_lone_level_and_other_folders_stay_apart() {
        assert!(grouped(&["a/RockLOD1.glb", "a/Rock.glb"]).is_empty());
        assert!(grouped(&["a/Rock_LOD1.glb"]).is_empty());
        assert!(grouped(&["a/Rock_LOD0.glb", "b/Rock_LOD1.glb"]).is_empty());
        assert!(grouped(&["a/ivy_a_lod.glb", "a/ivy_a.glb"]).is_empty());
        // Across format folders it is one folder, as every format group is
        let split = ["a/GLB/Rock_LOD0.glb", "a/FBX/Rock_LOD1.fbx"];
        assert_eq!(groups_of(&split), [split.to_vec()]);
    }

    #[test]
    fn only_models_group_by_level() {
        let paths = [
            "a/GLB/T_LOD1.png",
            "a/GLB/T_LOD0.png",
            "a/T.tga",
            "a/T_LOD1.tga",
        ];
        assert!(grouped(&paths).is_empty());
    }

    #[test]
    fn a_render_matches_a_models_levels_by_stem_without_the_suffix() {
        for (render, models) in [
            (
                "kit/Previews/Rock.png",
                ["kit/Rock_LOD0.glb", "kit/Rock_LOD1.glb"],
            ),
            (
                "kit/Previews/Rock_LOD0.png",
                ["kit/Rock.glb", "kit/Rock_LOD1.glb"],
            ),
            (
                "kit/Previews/Rock_LOD1.png",
                ["kit/Rock.glb", "kit/Rock_LOD1.fbx"],
            ),
        ] {
            let paths = [render, models[0], models[1]];
            let structure = derive(paths);
            assert_eq!(structure.roles[0], Some(SupportRole::ModelPreview));
            assert_eq!(structure.groups, [None, Some(1), Some(1)]);
            assert_eq!(structure.bundled_previews, [None, Some(0), None]);
        }
        // A lone level has its render too, and no level of another name does
        let lone = derive(["kit/Previews/Rock.png", "kit/Rock_LOD2.glb"]);
        assert_eq!(lone.bundled_previews, [None, Some(0)]);
        let other = derive(["kit/Previews/RockLOD1.png", "kit/Rock.glb"]);
        assert_eq!(other.roles[0], None);
    }

    #[test]
    fn support_files_never_group() {
        // Two marked folders' previews under format folders: each is a support file, so neither
        // groups with the other.
        let paths = [
            "kit/License.txt",
            "kit/GLB format/License.txt",
            "kit/GLB format/Preview.png",
            "kit/OBJ format/License.txt",
            "kit/OBJ format/Preview.png",
            "kit/GLB format/rock.glb",
            "kit/OBJ format/rock.obj",
        ];
        assert_eq!(hidden(&paths).len(), 5);
        assert_eq!(
            groups_of(&paths),
            [vec!["kit/GLB format/rock.glb", "kit/OBJ format/rock.obj"]]
        );
    }

    /// Each item of `paths` that has a bundled preview, with its render, in input order.
    fn bundled<'a>(paths: &[&'a str]) -> Vec<(&'a str, &'a str)> {
        derive(paths.iter().copied())
            .bundled_previews
            .iter()
            .enumerate()
            .filter_map(|(i, render)| render.map(|r| (paths[i], paths[r])))
            .collect()
    }

    #[test]
    fn a_kenney_render_is_its_models_hidden_bundled_preview() {
        let paths = [
            "3D assets/Car Kit/License.txt",
            "3D assets/Car Kit/Preview.png",
            "3D assets/Car Kit/Models/GLB format/sedan.glb",
            "3D assets/Car Kit/Models/FBX format/sedan.fbx",
            "3D assets/Car Kit/Models/OBJ format/sedan.obj",
            "3D assets/Car Kit/Models/GLB format/Textures/colormap.png",
            "3D assets/Car Kit/Models/OBJ format/Textures/colormap.png",
            "3D assets/Car Kit/Previews/sedan.png",
            // A render with no matching model
            "3D assets/Car Kit/Previews/truck.png",
        ];
        // The GLB leads the sedan and records the render, which no member does.
        assert_eq!(
            bundled(&paths),
            [(
                "3D assets/Car Kit/Models/GLB format/sedan.glb",
                "3D assets/Car Kit/Previews/sedan.png"
            )]
        );
        assert_eq!(
            hidden(&paths),
            [
                ("3D assets/Car Kit/License.txt", "doc"),
                ("3D assets/Car Kit/Preview.png", "cover"),
                ("3D assets/Car Kit/Previews/sedan.png", "model_preview"),
            ]
        );
        // The unmatched render stays an ordinary image on its own, and the matched one joins no
        // group.
        let structure = derive(paths);
        assert_eq!(structure.groups[8], None);
        assert_eq!(structure.groups[7], None);
        let previews = &structure.folders["3D assets/Car Kit/Previews"];
        assert_eq!((previews.item_count, previews.hidden_count), (1, 1));
        assert_eq!(structure.folders["3D assets/Car Kit"].item_count, 3);
    }

    #[test]
    fn a_render_matches_a_model_below_its_folders_parent_by_stem_ignoring_case() {
        let paths = [
            // `Preview/` and `renders/` hold renders too, and a model on its own records its own.
            "kit/Preview/Rock.PNG",
            "kit/deep/models/rock.glb",
            "kit/renders/tree.jpg",
            "kit/tree.fbx",
            // A model beside the render's folder's parent, not below it
            "a/Previews/barrel.png",
            "b/barrel.glb",
            // Not a render folder, and an image named like a model but no image
            "kit/Images/rock.png",
            "kit/Previews/notes.txt",
            "kit/notes.obj",
        ];
        assert_eq!(
            bundled(&paths),
            [
                ("kit/deep/models/rock.glb", "kit/Preview/Rock.PNG"),
                ("kit/tree.fbx", "kit/renders/tree.jpg"),
            ]
        );
        let roles: Vec<&str> = hidden(&paths).into_iter().map(|(p, _)| p).collect();
        assert_eq!(roles, ["kit/Preview/Rock.PNG", "kit/renders/tree.jpg"]);
    }

    #[test]
    fn a_render_at_the_library_root_matches_every_model_and_one_item_takes_the_first() {
        let paths = [
            "Previews/rock.png",
            "Renders/rock.png",
            "kit/rock.glb",
            "other/rock.glb",
        ];
        // Both models get a render, and each takes the one whose path sorts first.
        assert_eq!(
            bundled(&paths),
            [
                ("kit/rock.glb", "Previews/rock.png"),
                ("other/rock.glb", "Previews/rock.png"),
            ]
        );
        assert_eq!(hidden(&paths).len(), 2);
    }

    /// `derive` with each render's size from `sizes`, by path, and unknown for any other.
    fn derive_sized(paths: &[&str], sizes: &[(&str, (u32, u32))]) -> Structure {
        let sizes: HashMap<&str, (u32, u32)> = sizes.iter().copied().collect();
        super::derive(
            paths.iter().map(|p| (*p, 1)),
            &Overrides::new(),
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta::default(),
            |path| sizes.get(path).copied(),
        )
    }

    #[test]
    fn a_render_fits_when_both_its_sides_are_at_least_the_thumbnail_size() {
        assert!(fits(Some((512, 512))));
        assert!(fits(Some((1024, 600))));
        assert!(!fits(Some((64, 64))));
        assert!(!fits(Some((1024, 511))));
        assert!(!fits(Some((300, 900))));
        assert!(!fits(None));
    }

    #[test]
    fn a_small_render_is_still_its_models_bundled_preview_but_pictures_nothing() {
        let paths = ["kit/Models/sedan.glb", "kit/Previews/sedan.png"];
        for (size, pictured) in [
            (None, false),
            (Some((64, 64)), false),
            (Some((918, 515)), true),
        ] {
            let sizes: Vec<(&str, (u32, u32))> = size.map(|s| (paths[1], s)).into_iter().collect();
            let structure = derive_sized(&paths, &sizes);
            assert_eq!(structure.bundled_previews, [Some(1), None], "{size:?}");
            assert_eq!(structure.roles[1], Some(SupportRole::ModelPreview));
            assert_eq!(structure.render_sizes, [None, size]);
            assert_eq!(structure.pictured(0), pictured, "{size:?}");
            assert!(!structure.pictured(1));
        }
    }

    #[test]
    fn a_render_that_fits_beats_a_smaller_one_that_sorts_first() {
        // A model at the root of two render folders' parent: each renders it.
        let paths = [
            "kit/sedan.glb",
            "kit/Previews/sedan.png",
            "kit/Renders/sedan.png",
        ];
        let fitting = derive_sized(&paths, &[(paths[1], (64, 64)), (paths[2], (1024, 1024))]);
        assert_eq!(fitting.bundled_previews[0], Some(2));
        assert!(fitting.pictured(0));
        // When none fits, the first by path is the bundled preview, as when every one does.
        for sizes in [
            [(paths[1], (64, 64)), (paths[2], (128, 128))],
            [(paths[1], (512, 512)), (paths[2], (1024, 1024))],
        ] {
            let structure = derive_sized(&paths, &sizes);
            assert_eq!(structure.bundled_previews[0], Some(1), "{sizes:?}");
        }
        // Either way both stay renders.
        assert_eq!(
            fitting.roles,
            [
                None,
                Some(SupportRole::ModelPreview),
                Some(SupportRole::ModelPreview)
            ]
        );
    }

    #[test]
    fn an_image_the_webview_cant_display_is_no_render() {
        // A render with no thumbnail shows as itself, so it must be one the webview decodes.
        let paths = [
            "kit/Renders/rock.dds",
            "kit/Previews/tree.tga",
            "kit/Previews/barrel.webp",
            "kit/rock.glb",
            "kit/tree.glb",
            "kit/barrel.glb",
        ];
        assert_eq!(
            bundled(&paths),
            [("kit/barrel.glb", "kit/Previews/barrel.webp")]
        );
        assert_eq!(
            hidden(&paths),
            [("kit/Previews/barrel.webp", "model_preview")]
        );
    }

    #[test]
    fn an_image_that_is_already_a_support_file_is_no_render() {
        // `Previews/` is marked by its `Preview.png`, which stays a cover.
        let paths = [
            "kit/License.txt",
            "kit/Previews/Preview.png",
            "kit/preview.glb",
        ];
        assert_eq!(bundled(&paths), []);
        assert_eq!(
            hidden(&paths),
            [
                ("kit/License.txt", "doc"),
                ("kit/Previews/Preview.png", "cover"),
            ]
        );
    }

    #[test]
    fn a_packs_cover_is_its_first_preview_then_sample_then_model_then_image_then_visible_file() {
        let cover = |paths: &[&str]| info(&derive(paths.iter().copied()), "kit").cover.clone();
        let base = [
            "kit/License.txt",
            "kit/Models/rock.glb",
            "kit/Models/barrel.glb",
        ];
        let with = |extra: &[&'static str]| [&base[..], extra].concat();
        // With no preview or sample, a model, over any image; here two tie, so by path.
        assert_eq!(cover(&base).as_deref(), Some("kit/Models/barrel.glb"));
        assert_eq!(cover(&["kit/License.txt"]), None);
        assert_eq!(
            cover(&with(&["kit/Tiles/b.png", "kit/Tiles/a.png"])).as_deref(),
            Some("kit/Models/barrel.glb")
        );
        // With no model, the first image, then the first visible file.
        assert_eq!(
            cover(&["kit/License.txt", "kit/Tiles/b.png", "kit/Tiles/a.png"]).as_deref(),
            Some("kit/Tiles/a.png")
        );
        assert_eq!(
            cover(&["kit/License.txt", "kit/b.wav", "kit/a.wav"]).as_deref(),
            Some("kit/a.wav")
        );
        assert_eq!(
            cover(&with(&[
                "kit/Tiles/a.png",
                "kit/SampleB.png",
                "kit/SampleA.png"
            ]))
            .as_deref(),
            Some("kit/SampleA.png")
        );
        assert_eq!(
            cover(&with(&[
                "kit/Sample.png",
                "kit/Preview2.png",
                "kit/Preview.png"
            ]))
            .as_deref(),
            Some("kit/Preview.png")
        );
        // A preview that is no cover image (in `Previews/`, or a doc) doesn't count as one.
        assert_eq!(
            cover(&with(&[
                "kit/Previews/rock.png",
                "kit/Preview.pdf",
                "kit/Sample.png"
            ]))
            .as_deref(),
            Some("kit/Sample.png")
        );
        // A marked folder inside the pack holds cover images too.
        assert_eq!(
            cover(&with(&["kit/Sources/Preview.png", "kit/Tiles/a.png"])).as_deref(),
            Some("kit/Sources/Preview.png")
        );
        // A preview wins over a sample that sorts before it.
        assert_eq!(
            cover(&with(&["kit/Sample.png", "kit/Sources/Preview.png"])).as_deref(),
            Some("kit/Sources/Preview.png")
        );
    }

    /// The cover of a pack holding `files`, each a path and its size, with a license marking it.
    fn sized_cover(files: &[(&'static str, i64)], overrides: &Overrides) -> Option<String> {
        let structure = super::derive(
            files.iter().copied().chain([("kit/License.txt", 1)]),
            overrides,
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta {
                image: Some("kit/Art/hero.png".to_string()),
                ..PackageMeta::default()
            },
            |_| None,
        );
        info(&structure, "kit").cover.clone()
    }

    #[test]
    fn a_packs_largest_model_is_its_biggest_visible_model_item_by_size_ties_by_path() {
        let none = Overrides::new();
        // The biggest model, whatever its path or the size of an image or a sound
        assert_eq!(
            sized_cover(
                &[
                    ("kit/a.glb", 10),
                    ("kit/z.glb", 30),
                    ("kit/m.glb", 20),
                    ("kit/huge.png", 900),
                    ("kit/huge.wav", 900),
                ],
                &none
            )
            .as_deref(),
            Some("kit/z.glb")
        );
        // Models that tie go by path.
        assert_eq!(
            sized_cover(
                &[("kit/b.glb", 7), ("kit/a.glb", 7), ("kit/c.glb", 1)],
                &none
            )
            .as_deref(),
            Some("kit/a.glb")
        );
        // A group's main item, by its own size: a bigger member isn't a grid item.
        assert_eq!(
            sized_cover(
                &[
                    ("kit/rock.glb", 5),
                    ("kit/rock.fbx", 500),
                    ("kit/tree.glb", 9)
                ],
                &none
            )
            .as_deref(),
            Some("kit/tree.glb")
        );
        // Any model counts, one that takes no preview too.
        assert_eq!(
            sized_cover(&[("kit/big.blend", 900), ("kit/rock.glb", 5)], &none).as_deref(),
            Some("kit/big.blend")
        );
        assert_eq!(
            sized_cover(&[("kit/big.blend", 900), ("kit/tile.png", 5)], &none).as_deref(),
            Some("kit/big.blend")
        );
        // A preview and a sample still beat the biggest model.
        for image in ["kit/Preview.png", "kit/Sample.png"] {
            assert_eq!(
                sized_cover(&[("kit/rock.glb", 900), (image, 1)], &none).as_deref(),
                Some(image)
            );
        }
    }

    #[test]
    fn your_cover_and_the_datapackage_image_beat_the_largest_model() {
        let package = [
            ("kit/rock.glb", 900),
            ("kit/Art/hero.png", 1),
            ("kit/Art/mine.png", 1),
            ("kit/datapackage.json", 1),
        ];
        assert_eq!(
            sized_cover(&package, &Overrides::new()).as_deref(),
            Some("kit/Art/hero.png")
        );
        let edit = PackOverride {
            cover_path: Some("kit/Art/mine.png".to_string()),
            ..PackOverride::default()
        };
        let overrides = Overrides::from([("kit".to_string(), edit)]);
        assert_eq!(
            sized_cover(&package, &overrides).as_deref(),
            Some("kit/Art/mine.png")
        );
    }

    #[test]
    fn each_pack_takes_the_cover_and_license_from_its_own_files() {
        let structure = derive(KENNEY_3D_KIT);
        let car = info(&structure, "3D assets/Car Kit");
        assert_eq!(car.cover.as_deref(), Some("3D assets/Car Kit/Preview.png"));
        assert_eq!(
            car.license.as_ref().map(|l| l.path.as_str()),
            Some("3D assets/Car Kit/License.txt")
        );
        // A pack whose only file is its license has no cover.
        let holiday = info(&structure, "3D assets/Holiday Kit");
        assert_eq!(
            (holiday.name.as_str(), &holiday.cover),
            ("Holiday Kit", &None)
        );
        assert!(structure.folders["3D assets"].pack.is_none());
        // Only a license directly in the pack names it.
        let inner = derive(["kit/Preview.png", "kit/Sprites/License.txt"]);
        assert_eq!(info(&inner, "kit").license, None);
    }

    /// A license that says `kind` and has a Kenney header naming `name`, at version 1.0.
    fn kenney(name: &str, kind: LicenseKind) -> LicenseText {
        LicenseText {
            kind,
            header: Some(PackHeader {
                name: name.to_string(),
                version: Some("1.0".to_string()),
                author: Some("Kenney".to_string()),
            }),
        }
    }

    #[test]
    fn a_packs_name_is_its_license_header_name_else_its_folder_name() {
        let structure = super::derive(
            KENNEY_3D_KIT.map(|p| (p, 1)),
            &Overrides::new(),
            &UnityMaterials::new(),
            |path| {
                if path == "3D assets/Car Kit/License.txt" {
                    kenney("Car Kit Deluxe", LicenseKind::Cc0)
                } else {
                    LicenseText::default()
                }
            },
            |_| PackageMeta::default(),
            |_| None,
        );
        let car = info(&structure, "3D assets/Car Kit");
        assert_eq!(car.name, "Car Kit Deluxe");
        assert_eq!(
            car.license.as_ref().map(|l| &l.text),
            Some(&kenney("Car Kit Deluxe", LicenseKind::Cc0))
        );
        assert_eq!(
            info(&structure, "3D assets/Holiday Kit").name,
            "Holiday Kit"
        );
        // The folder keeps its own name in the tree.
        assert_eq!(structure.folders["3D assets/Car Kit"].name, "Car Kit");
    }

    #[test]
    fn a_packs_gallery_is_every_cover_image_by_path() {
        let structure = derive(KENNEY_3D_KIT);
        assert_eq!(
            info(&structure, "3D assets/Car Kit").gallery,
            [
                "3D assets/Car Kit/Preview.png",
                "3D assets/Car Kit/Sample.png"
            ]
        );
        assert!(info(&structure, "3D assets/Holiday Kit").gallery.is_empty());
        // Cover images in a marked folder inside the pack join it; a render, a doc named
        // `Preview` and an image under another name don't.
        let structure = derive([
            "kit/License.txt",
            "kit/Sample2.png",
            "kit/Sources/Preview.jpg",
            "kit/Models/rock.glb",
            "kit/Previews/rock.png",
            "kit/Preview.pdf",
            "kit/Tiles/tile.png",
        ]);
        assert_eq!(
            info(&structure, "kit").gallery,
            ["kit/Sample2.png", "kit/Sources/Preview.jpg"]
        );
    }

    #[test]
    fn a_pack_counts_every_file_below_it_by_kind_with_their_total_size() {
        let sizes = [10, 200, 300, 4_000, 50, 6_000, 7_000, 80, 9];
        let structure = super::derive(
            KENNEY_3D_KIT.into_iter().zip(sizes),
            &Overrides::new(),
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta::default(),
            |_| None,
        );
        let car = info(&structure, "3D assets/Car Kit");
        // Support files and every group member count, the render and the license included.
        assert_eq!(
            car.kinds,
            BTreeMap::from([
                ("3d_model".to_string(), 3),
                ("document".to_string(), 1),
                ("texture".to_string(), 4),
            ])
        );
        assert_eq!(
            car.size_bytes,
            10 + 200 + 300 + 4_000 + 50 + 6_000 + 7_000 + 80
        );
        let holiday = info(&structure, "3D assets/Holiday Kit");
        assert_eq!((holiday.kinds.len(), holiday.size_bytes), (1, 9));
        // Files at any depth count, those in a marked folder inside the pack included.
        let structure = super::derive(
            [
                ("kit/License.txt", 1),
                ("kit/Extra/License.txt", 2),
                ("kit/Extra/a/b.glb", 4),
            ],
            &Overrides::new(),
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta::default(),
            |_| None,
        );
        assert_eq!(info(&structure, "kit").size_bytes, 7);
        // A library that is one pack counts each file once, those at its root included.
        let structure = super::derive(
            [("License.txt", 1), ("rock.png", 2), ("Tiles/a.png", 4)],
            &Overrides::new(),
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |_| PackageMeta::default(),
            |_| None,
        );
        let root = info(&structure, "");
        assert_eq!((root.kinds.values().sum::<i64>(), root.size_bytes), (3, 7));
    }

    /// A Kenney `License.txt` as Kenney ships it, from the bench library's Car Kit.
    const KENNEY_LICENSE: &str = "\u{feff}\t\r\n\r\n\tCar Kit (3.1)\r\n\r\n\tCreated/distributed by Kenney (www.kenney.nl)\r\n\tCreation date: 02-04-2026 14:03\r\n\t\r\n\t\t\t------------------------------\r\n\r\n\tLicense: (Creative Commons Zero, CC0)\r\n\thttp://creativecommons.org/publicdomain/zero/1.0/\r\n\r\n\tYou can use this content for personal, educational, and commercial purposes.\r\n\r\n\tSupport by crediting 'Kenney' or 'www.kenney.nl' (this is not a requirement)\r\n";
    /// A KayKit `LICENSE.txt`: CC0, with a header naming its own author.
    const KAYKIT_LICENSE: &str = "KayKit : Adventurers (1.0)\n\nCreated and distributed by Kay Lousberg (www.kaylousberg.com)\n\n------------------------------\n\nLicense: (Creative Commons Zero, CC0)\nhttp://creativecommons.org/publicdomain/zero/1.0/\n\nThis content is free to use in personal, educational and commercial projects.\n";
    const MIT_LICENSE: &str = "MIT License\n\nCopyright (c) 2024 Some Author\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\nof this software and associated documentation files (the \"Software\"), to deal\nin the Software without restriction, including without limitation the rights\nto use, copy, modify, merge, publish, distribute, sublicense, and/or sell\ncopies of the Software.\n\nTHE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND.\n";

    #[test]
    fn a_kenney_license_gives_the_name_version_author_and_cc0() {
        assert_eq!(
            parse_license(KENNEY_LICENSE),
            LicenseText {
                kind: LicenseKind::Cc0,
                header: Some(PackHeader {
                    name: "Car Kit".to_string(),
                    version: Some("3.1".to_string()),
                    author: Some("Kenney".to_string()),
                }),
            }
        );
        // The older byline, with no version
        assert_eq!(
            kenney_header("Top-down Tanks Remastered\n\tby  Kenney Vleugels (Kenney.nl)\n"),
            Some(PackHeader {
                name: "Top-down Tanks Remastered".to_string(),
                version: None,
                author: Some("Kenney Vleugels".to_string()),
            })
        );
    }

    #[test]
    fn a_kaykit_or_mit_license_has_its_kind_and_no_kenney_header() {
        assert_eq!(
            parse_license(KAYKIT_LICENSE),
            LicenseText {
                kind: LicenseKind::Cc0,
                header: None,
            }
        );
        assert_eq!(
            parse_license(MIT_LICENSE),
            LicenseText {
                kind: LicenseKind::Mit,
                header: None,
            }
        );
        // The MIT text without its title
        assert_eq!(
            license_kind(&MIT_LICENSE.replace("MIT License\n", "")),
            LicenseKind::Mit
        );
    }

    #[test]
    fn a_license_is_recognized_by_its_name_or_url_else_unknown() {
        for (text, kind) in [
            ("Licensed under CC0 1.0 Universal", LicenseKind::Cc0),
            (
                "https://creativecommons.org/licenses/by/4.0/",
                LicenseKind::CcBy,
            ),
            ("License: CC-BY 4.0. Credit the author.", LicenseKind::CcBy),
            (
                "Creative Commons Attribution 4.0 International",
                LicenseKind::CcBy,
            ),
            (
                "https://creativecommons.org/licenses/by-sa/4.0/",
                LicenseKind::CcBySa,
            ),
            ("Released as CC BY-SA 3.0", LicenseKind::CcBySa),
            (
                "Creative Commons Attribution-ShareAlike 4.0",
                LicenseKind::CcBySa,
            ),
            (
                "Apache License\nVersion 2.0, January 2004",
                LicenseKind::Apache2,
            ),
            ("SPDX-License-Identifier: Apache-2.0", LicenseKind::Apache2),
            (
                "http://www.apache.org/licenses/LICENSE-2.0",
                LicenseKind::Apache2,
            ),
            ("SIL OPEN FONT LICENSE Version 1.1", LicenseKind::Ofl),
            ("https://openfontlicense.org", LicenseKind::Ofl),
            // The license named first wins.
            ("CC-BY 4.0, or else MIT license", LicenseKind::CcBy),
            // Others it doesn't recognize
            (
                "Creative Commons Attribution-NonCommercial 4.0",
                LicenseKind::Unknown,
            ),
            (
                "https://creativecommons.org/licenses/by-nc/4.0/",
                LicenseKind::Unknown,
            ),
            ("CC BY-NC-SA 4.0", LicenseKind::Unknown),
            ("Apache License 1.1", LicenseKind::Unknown),
            (
                "Creative Commons Attribution Non Commercial 4.0",
                LicenseKind::Unknown,
            ),
            (
                "Creative Commons Attribution, Non-Commercial (CC BY-NC 4.0)",
                LicenseKind::Unknown,
            ),
            (
                "Licensed under Creative Commons Attribution (CC BY-NC 4.0)",
                LicenseKind::Unknown,
            ),
            (
                "Creative Commons Attribution-NoDerivatives 4.0",
                LicenseKind::Unknown,
            ),
            ("CC BY ND 4.0", LicenseKind::Unknown),
            // A name inside another word is no name.
            (
                "You may not permit licensees to sell the assets.",
                LicenseKind::Unknown,
            ),
            (
                "Do not submit licensed assets to stores.",
                LicenseKind::Unknown,
            ),
            (
                "There is a limit license holders must respect.",
                LicenseKind::Unknown,
            ),
            ("Use the arcc0 tool.", LicenseKind::Unknown),
            (
                "Creative Commons Attribution Share Alike 4.0",
                LicenseKind::CcBySa,
            ),
            (
                "All rights reserved. Do not redistribute.",
                LicenseKind::Unknown,
            ),
            ("", LicenseKind::Unknown),
        ] {
            assert_eq!(license_kind(text), kind, "{text:?}");
        }
    }

    #[test]
    fn the_kenney_header_names_the_pack_without_its_version() {
        let header = |text: &str| kenney_header(text).map(|h| (h.name, h.version));
        let kenney = "\u{feff}\r\n\tCar Kit (3.1)\r\n\r\n\tCreated/distributed by Kenney (www.kenney.nl)\r\n\tCreation date: 02-04-2026\r\n";
        assert_eq!(
            header(kenney),
            Some(("Car Kit".to_string(), Some("3.1".to_string())))
        );
        for (title, name, version) in [
            ("Input Prompts (1.5A)", "Input Prompts", Some("1.5A")),
            (
                "Space Kit (1.2) Exclusive",
                "Space Kit Exclusive",
                Some("1.2"),
            ),
            ("Sketch Desert 1.0", "Sketch Desert 1.0", None),
            ("Generic Items #1", "Generic Items #1", None),
            ("Platformer Pack (Redux)", "Platformer Pack (Redux)", None),
        ] {
            let text = format!("{title}\n\nCreated/distributed by Kenney (www.kenney.nl)\n");
            assert_eq!(
                header(&text),
                Some((name.to_string(), version.map(str::to_string))),
                "{title}"
            );
        }
        // The older byline
        assert_eq!(
            header("Roguelike Indoor pack\nby Kenney Vleugels (Kenney.nl)\n---"),
            Some(("Roguelike Indoor pack".to_string(), None))
        );
        // Another license's first line names no pack.
        for text in [
            MIT_LICENSE,
            KAYKIT_LICENSE,
            "Creative Commons Zero v1.0 Universal\n\nCC0 1.0 Universal\n",
            "Car Kit (3.1)",
            "",
            // A byline that doesn't name Kenney
            "License Agreement\n\nBy downloading this pack you agree to these terms.\n",
            "Space Pack\n\nCreated/distributed by Someone Else\n",
        ] {
            assert_eq!(header(text), None, "{text:?}");
        }
    }

    #[test]
    fn ui_pack_sprites_stack_across_their_scale_and_vector_copies_but_not_their_colors() {
        let paths = [
            UI_PACK.to_vec(),
            vec![
                "UI assets/UI Pack/PNG/Red/Default/button_rectangle.png",
                "UI assets/UI Pack/PNG/Red/Double/button_rectangle.png",
                "UI assets/UI Pack/Vector/Red/button_rectangle.svg",
            ],
        ]
        .concat();
        assert_eq!(
            groups_of(&paths),
            [
                vec![
                    "UI assets/UI Pack/PNG/Blue/Default/button_rectangle.png",
                    "UI assets/UI Pack/PNG/Blue/Double/button_rectangle.png",
                    "UI assets/UI Pack/Vector/Blue/button_rectangle.svg",
                ],
                vec![
                    "UI assets/UI Pack/PNG/Red/Default/button_rectangle.png",
                    "UI assets/UI Pack/PNG/Red/Double/button_rectangle.png",
                    "UI assets/UI Pack/Vector/Red/button_rectangle.svg",
                ],
            ]
        );
        // Each color's folders count its stack once, next to the spritesheet, and the vector
        // folder holds the stack without its main item.
        let structure = derive(paths.iter().copied());
        let count = |path: &str| structure.folders[path].item_count;
        assert_eq!(count("UI assets/UI Pack"), 3);
        assert_eq!(count("UI assets/UI Pack/PNG"), 2);
        assert_eq!(count("UI assets/UI Pack/Vector/Blue"), 1);
        assert_eq!(
            structure.folders["UI assets/UI Pack/Vector"].split_groups,
            2
        );
        assert_eq!(structure.folders["UI assets/UI Pack/PNG"].split_groups, 0);
    }

    #[test]
    fn kenney_2d_sprites_stack_in_the_current_and_the_old_style() {
        // The current style ships each sprite once, so nothing stacks, and two tiles that share a
        // name in different folders are different pictures.
        assert_eq!(groups_of(&KENNEY_2D), [] as [Vec<&str>; 0]);
        // The old style ships PNG and vector copies under matching folders, and Holiday Pack's
        // `Default size/` and `Retina/` copies.
        let old = [
            "2D assets/Abstract Platformer/License.txt",
            "2D assets/Abstract Platformer/Preview.png",
            "2D assets/Abstract Platformer/PNG/Players/Player Blue/playerBlue_walk1.png",
            "2D assets/Abstract Platformer/PNG/Players/Player Green/playerGreen_walk1.png",
            "2D assets/Abstract Platformer/Vector/Players/Player Blue/playerBlue_walk1.svg",
            "2D assets/Abstract Platformer/Spritesheet/spritesheet_complete.png",
            "2D assets/Abstract Platformer/Vector/vector_complete.svg",
        ];
        assert_eq!(
            groups_of(&old),
            [vec![
                "2D assets/Abstract Platformer/PNG/Players/Player Blue/playerBlue_walk1.png",
                "2D assets/Abstract Platformer/Vector/Players/Player Blue/playerBlue_walk1.svg",
            ]]
        );
        assert_eq!(
            groups_of(&HOLIDAY_PACK),
            [vec![
                "2D assets/Holiday Pack 2016/PNG/RTS pack/Default size/tree.png",
                "2D assets/Holiday Pack 2016/PNG/RTS pack/Retina/tree.png",
            ]]
        );
    }

    #[test]
    fn same_named_tiles_in_different_folders_stay_apart() {
        let paths = [
            "2D assets/Pixel Platformer/Tiles/tile_0000.png",
            "2D assets/Pixel Platformer/Tiles/Characters/tile_0000.png",
            "2D assets/Tiny Town/Tiles/tile_0000.png",
            "2D assets/Tiny Dungeon/Tilemap/tile_0000.png",
        ];
        assert_eq!(grouped(&paths), []);
        assert_eq!(derive(paths).folders[""].item_count, 4);
    }

    #[test]
    fn scale_folders_stack_by_name_note_and_ending_but_style_and_color_folders_do_not() {
        let stacked: [&[&str]; 8] = [
            &["p/Default/a.png", "p/Double/a.png", "p/Retina/a.png"],
            &["p/1x/a.png", "p/2x/a.png", "p/3x/a.png", "p/4x/a.png"],
            &["p/Default (64px)/a.png", "p/Double (128px)/a.png"],
            &["p/Default/a.png", "p/Large (2×)/a.png", "p/Vector/a.svg"],
            &["p/PNG/Sprites/a.png", "p/PNG/Sprites X2/a.png"],
            &[
                "p/PNG/Poses/a.png",
                "p/PNG/Poses HD/a.png",
                "p/HD/Poses/a.png",
            ],
            &[
                "p/PNG/Dark/a.png",
                "p/PNG/Dark (2×)/a.png",
                "p/SVG/Dark/a.svg",
            ],
            &[
                "p/a.png",
                "p/x2/a.png",
                "p/Vectors/a.svg",
                "p/Default size/A.PNG",
            ],
        ];
        for paths in stacked {
            assert_eq!(groups_of(paths).len(), 1, "{paths:?}");
            assert_eq!(grouped(paths).len(), paths.len(), "{paths:?}");
        }
        let apart: [&[&str]; 6] = [
            &["p/PNG/Dark/a.png", "p/PNG/Light/a.png"],
            &["p/PNG/Blue/a.png", "p/PNG/Red/a.png"],
            &["p/Tiles (Black)/a.png", "p/Tiles (White)/a.png"],
            &["p/Fantasy (128px)/a.png", "p/Space (128px)/a.png"],
            &["p/PNG/Dark (2×)/a.png", "p/PNG/Light/a.png"],
            &["p/Small tiles/a.png", "p/Large tiles/a.png"],
        ];
        for paths in apart {
            assert_eq!(grouped(paths), [], "{paths:?}");
        }
    }

    #[test]
    fn a_stack_is_led_by_a_png_then_by_the_default_scale() {
        let main = |paths: &[&'static str]| groups_of(paths)[0][0];
        // A PNG before a vector or a JPEG, even a larger one
        assert_eq!(
            main(&["p/Vector/a.svg", "p/Default/a.jpg", "p/Double/a.png"]),
            "p/Double/a.png"
        );
        // The default scale before a larger one, whatever their paths
        assert_eq!(
            main(&["p/Double/a.png", "p/Default/a.png"]),
            "p/Default/a.png"
        );
        assert_eq!(main(&["p/2x/a.png", "p/1x/a.png"]), "p/1x/a.png");
        assert_eq!(main(&["p/Retina/a.png", "p/a.png"]), "p/a.png");
        assert_eq!(
            main(&["p/Sprites X2/a.png", "p/Sprites/a.png"]),
            "p/Sprites/a.png"
        );
        // Two copies at the default scale: the path that sorts first ignoring case
        assert_eq!(main(&["p/PNG/a.png", "p/Default/a.png"]), "p/Default/a.png");
    }

    #[test]
    fn grouped_files_support_files_and_models_never_stack() {
        let paths = [
            // A pack's covers in a scale folder and beside it
            "kit/License.txt",
            "kit/Preview.png",
            "kit/Default/Preview.png",
            // A texture's copies under model format folders are a format group already. A scale
            // copy beside the GLB one shares its stack folder, but doesn't join it.
            "kit/Models/GLB format/Textures/colormap.png",
            "kit/Models/OBJ format/Textures/colormap.png",
            "kit/Models/GLB format/Textures/Double/colormap.png",
            // A render is its model's bundled preview
            "kit/Models/GLB format/barrel.glb",
            "kit/Previews/barrel.png",
            "kit/Default/barrel.png",
            // A model and a sprite that share a name
            "kit/PNG/crate.png",
            "kit/crate.glb",
        ];
        assert_eq!(
            groups_of(&paths),
            [vec![
                "kit/Models/GLB format/Textures/colormap.png",
                "kit/Models/OBJ format/Textures/colormap.png",
            ]]
        );
        assert_eq!(derive(paths).groups[5], None, "the scale copy stacks");
    }

    /// Every `folders` row, every asset's support role, the main item's path of every grouped
    /// asset, and every bundled preview, in path order.
    #[derive(Debug, PartialEq)]
    pub(crate) struct DerivedRows {
        pub folders: Vec<FolderRow>,
        pub roles: Vec<(String, Option<String>)>,
        pub groups: Vec<(String, Option<String>)>,
        pub bundled_previews: Vec<(String, String)>,
    }

    /// What the pass has written to `pool`, for comparing a library with a fresh pass. A license's
    /// parser, size and mtime are left out: they record when the pass last read the file, which
    /// depends on the files on disk, not on the derived structure. So is a pack's total size,
    /// which sums its files' sizes on disk.
    pub(crate) async fn derived_rows(pool: &Pool<Sqlite>) -> DerivedRows {
        let rows: Vec<FolderRow> = sqlx::query_as(
            "SELECT path, parent_path, name, is_pack, item_count, hidden_count, split_groups,
                    pack_json
             FROM folders ORDER BY path",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        let folders = rows
            .into_iter()
            .map(
                |(path, parent, name, is_pack, items, hidden, split, pack_json)| {
                    let pack_json = pack_json.map(|json| {
                        let mut pack = parse_pack(Some(&json)).expect("pack_json holds pack info");
                        if let Some(license) = pack.license.as_mut() {
                            (license.parser, license.size_bytes, license.modified_at) = (0, 0, 0);
                        }
                        pack.size_bytes = 0;
                        serde_json::to_string(&pack).unwrap()
                    });
                    (path, parent, name, is_pack, items, hidden, split, pack_json)
                },
            )
            .collect();
        let roles = sqlx::query_as("SELECT file_path, support_role FROM assets ORDER BY file_path")
            .fetch_all(pool)
            .await
            .unwrap();
        let groups = sqlx::query_as(
            "SELECT a.file_path, m.file_path FROM assets a JOIN assets m ON m.id = a.group_id
             ORDER BY a.file_path",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        let bundled_previews = sqlx::query_as(
            "SELECT file_path, bundled_preview FROM assets WHERE bundled_preview IS NOT NULL
             ORDER BY file_path",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        DerivedRows {
            folders,
            roles,
            groups,
            bundled_previews,
        }
    }

    /// The rows a fresh library holding `paths` gets from its first pass.
    pub(crate) async fn fresh_pass(paths: &[&str]) -> DerivedRows {
        let pool = memory_library_pool().await;
        for path in paths {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        derived_rows(&pool).await
    }

    /// Indexes `path`, with its id the path itself and its preview done.
    pub(crate) async fn insert_path(pool: &Pool<Sqlite>, path: &str) {
        insert_with_preview(pool, path, "done").await;
    }

    async fn insert_with_preview(pool: &Pool<Sqlite>, path: &str, preview_status: &str) {
        let name = path.rsplit('/').next().unwrap();
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase();
        sqlx::query(
            "INSERT INTO assets (id, file_path, file_name, extension, kind, size_bytes, modified_at, indexed_at, preview_status)
             VALUES (?, ?, ?, ?, ?, 1, 0, 0, ?)",
        )
        .bind(path)
        .bind(path)
        .bind(name)
        .bind(&ext)
        .bind(AssetKind::from_extension(&ext).as_str())
        .bind(preview_status)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Records an imported pack at `target` whose committed build is `current_build`, with
    /// each `(build id, path)` of `outputs` as a manifest row.
    pub(crate) async fn insert_import(
        pool: &Pool<Sqlite>,
        target: &str,
        current_build: Option<&str>,
        outputs: &[(&str, &str)],
    ) {
        sqlx::query(
            "INSERT INTO imports (id, original_path, original_size, original_mtime_ns,
             original_sha256, kind, created_at)
             VALUES (?1, '/originals/' || ?1 || '.unitypackage', 1, 0, '', 'unitypackage', 0);
             INSERT INTO import_packs (id, import_id, target, preset, current_build)
             VALUES (?1, ?1, ?1, 'unity', ?2)",
        )
        .bind(target)
        .bind(current_build)
        .execute(pool)
        .await
        .unwrap();
        for (build, path) in outputs {
            sqlx::query(
                "INSERT INTO import_outputs (pack_id, build_id, path, size, mtime_ns, sha256,
                 origin) VALUES (?, ?, ?, 1, 0, '', 'extracted')",
            )
            .bind(target)
            .bind(build)
            .bind(path)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    #[test]
    fn an_imported_unity_material_is_a_hidden_unity_support_file_and_derive_reads_no_file() {
        let paths = [
            "Pub/Pack/Materials/Rock.mat",
            "Pub/Pack/Models/Rock.fbx",
            "Pub/Pack/Textures/Rock.png",
            "Other/Glass.mat",
        ];
        let unity = UnityMaterials::from([
            "Pub/Pack/Materials/Rock.mat".to_string(),
            // Only a `.mat` is a Unity material, whatever the set holds.
            "Pub/Pack/Textures/Rock.png".to_string(),
        ]);
        // The file system is unavailable: every read fails the test.
        let structure = super::derive(
            paths.map(|p| (p, 1)),
            &Overrides::new(),
            &unity,
            |path| panic!("read the license {path}"),
            |path| panic!("read the package {path}"),
            |path| panic!("read the render {path}"),
        );
        assert_eq!(
            structure.roles,
            [Some(SupportRole::Unity), None, None, None],
            "the material outside the import keeps its kind and stays visible"
        );
        assert_eq!(SupportRole::Unity.as_str(), "unity");
        let pack = &structure.folders["Pub/Pack"];
        assert_eq!((pack.item_count, pack.hidden_count), (2, 1));
        assert_eq!(structure.folders["Other"].item_count, 1);
        // With no Unity materials, the same `.mat` is an ordinary file.
        assert_eq!(derive(paths).roles, [None; 4]);
    }

    #[tokio::test]
    async fn the_pass_hides_the_unity_materials_of_the_committed_build_only() {
        let pool = memory_library_pool().await;
        let paths = [
            "Loose/Glass.mat",
            "Pub/Pack/Old.mat",
            "Pub/Pack/Rock.fbx",
            "Pub/Pack/Rock.mat",
            "Pub/Unbuilt/Moss.mat",
        ];
        for path in paths {
            insert_path(&pool, path).await;
        }
        // Build b1 shipped `Old.mat.meta`, the committed b2 ships `Rock.mat.meta` instead, and a
        // pack that never committed has a manifest of a build that failed.
        insert_import(
            &pool,
            "Pub/Pack",
            Some("b2"),
            &[
                ("b1", "Pub/Pack/Old.mat"),
                ("b1", "Pub/Pack/Old.mat.meta"),
                ("b2", "Pub/Pack/Old.mat"),
                ("b2", "Pub/Pack/Rock.fbx"),
                ("b2", "Pub/Pack/Rock.mat"),
                ("b2", "Pub/Pack/Rock.mat.meta"),
            ],
        )
        .await;
        insert_import(
            &pool,
            "Pub/Unbuilt",
            None,
            &[
                ("b3", "Pub/Unbuilt/Moss.mat"),
                ("b3", "Pub/Unbuilt/Moss.mat.meta"),
            ],
        )
        .await;
        assert_eq!(
            read_unity_materials(&pool).await.unwrap(),
            UnityMaterials::from(["Pub/Pack/Rock.mat".to_string()])
        );
        let roles = |pool: Pool<Sqlite>| async move {
            sqlx::query_as::<_, (String, Option<String>)>(
                "SELECT file_path, support_role FROM assets
                 WHERE support_role IS NOT NULL ORDER BY file_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        };
        // The library isn't mounted, so the pass reads no file for this either.
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            roles(pool.clone()).await,
            [("Pub/Pack/Rock.mat".to_string(), Some("unity".to_string()))]
        );
        let pack: (i64, i64) =
            sqlx::query_as("SELECT item_count, hidden_count FROM folders WHERE path = 'Pub/Pack'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(pack, (2, 1));

        // Committing b1 instead, as a rollback to it does, shows `Rock.mat` and hides `Old.mat`.
        sqlx::query("UPDATE import_packs SET current_build = 'b1' WHERE id = 'Pub/Pack'")
            .execute(&pool)
            .await
            .unwrap();
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            roles(pool.clone()).await,
            [("Pub/Pack/Old.mat".to_string(), Some("unity".to_string()))]
        );
    }

    #[tokio::test]
    async fn a_rerun_with_no_changes_writes_nothing() {
        let pool = memory_library_pool().await;
        for path in KENNEY {
            insert_path(&pool, path).await;
        }
        // 10 folders, the one support file and the two files of a group
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 13);
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        assert_eq!(derived_rows(&pool).await, fresh_pass(&KENNEY).await);
    }

    #[tokio::test]
    async fn a_removed_file_rewrites_only_its_ancestors_and_the_folders_it_empties() {
        let pool = memory_library_pool().await;
        for path in KENNEY {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        sqlx::query("DELETE FROM assets WHERE file_path = '2D assets/UI Pack/PNG/button.png'")
            .execute(&pool)
            .await
            .unwrap();

        // The root's count changes, and the three folders it emptied go.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 4);
        let rest: Vec<&str> = KENNEY
            .into_iter()
            .filter(|p| !p.starts_with("2D assets/"))
            .collect();
        assert_eq!(derived_rows(&pool).await, fresh_pass(&rest).await);
    }

    #[tokio::test]
    async fn removing_a_packs_only_marker_unmarks_it_and_shows_its_support_files() {
        let pool = memory_library_pool().await;
        let paths = ["kit/License.txt", "kit/Readme.txt", "kit/rock.glb"];
        for path in paths {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            derived_rows(&pool).await.roles,
            [
                ("kit/License.txt".to_string(), Some("doc".to_string())),
                ("kit/Readme.txt".to_string(), Some("doc".to_string())),
                ("kit/rock.glb".to_string(), None),
            ]
        );
        sqlx::query("DELETE FROM assets WHERE file_path = 'kit/License.txt'")
            .execute(&pool)
            .await
            .unwrap();

        // `kit` and the root change, and the Readme loses its role.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 3);
        assert_eq!(
            derived_rows(&pool).await,
            fresh_pass(&["kit/Readme.txt", "kit/rock.glb"]).await
        );
    }

    /// A library over `KENNEY_3D_KIT` plus a category with two packs inside, for the override
    /// tests.
    const OVERRIDDEN: [&str; 13] = [
        "3D assets/Car Kit/License.txt",
        "3D assets/Car Kit/Preview.png",
        "3D assets/Car Kit/Sample.png",
        "3D assets/Car Kit/Models/GLB format/sedan.glb",
        "3D assets/Car Kit/Models/GLB format/Textures/colormap.png",
        "3D assets/Car Kit/Models/FBX format/sedan.fbx",
        "3D assets/Car Kit/Models/OBJ format/sedan.obj",
        "3D assets/Car Kit/Previews/sedan.png",
        "3D assets/Holiday Kit/License.txt",
        "Other/License.txt",
        "Other/A/License.txt",
        "Other/A/a.glb",
        "Other/B/Preview.png",
    ];

    /// Your edits for the override tests: a nested pack, a detection removed, and a name and a
    /// cover.
    const EDITS: &str = "INSERT INTO pack_overrides (path, mark, name, cover_path, updated_at)
        VALUES ('3D assets/Car Kit/Models', 'pack', NULL, NULL, 0),
               ('Other', 'not_pack', NULL, NULL, 0),
               ('3D assets/Car Kit', NULL, 'My cars', '3D assets/Car Kit/Previews/sedan.png', 0)";

    /// The rows a fresh library holding `paths`, with your `edits` (SQL), gets from its first
    /// pass.
    async fn fresh_pass_with(paths: &[&str], edits: &str) -> DerivedRows {
        let pool = memory_library_pool().await;
        for path in paths {
            insert_path(&pool, path).await;
        }
        run(&pool, edits).await;
        rebuild(&pool, unmounted()).await.unwrap();
        derived_rows(&pool).await
    }

    #[tokio::test]
    async fn an_override_leaves_the_rows_exactly_as_a_fresh_pass_would() {
        let pool = memory_library_pool().await;
        for path in OVERRIDDEN {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        let before = derived_rows(&pool).await;
        run(&pool, EDITS).await;
        assert!(rebuild(&pool, unmounted()).await.unwrap() > 0);
        let after = derived_rows(&pool).await;
        assert_ne!(after, before);
        assert_eq!(after, fresh_pass_with(&OVERRIDDEN, EDITS).await);
        let packs: Vec<(String, String)> = rows(
            &pool,
            "SELECT path, json_extract(pack_json, '$.name') FROM folders WHERE is_pack ORDER BY path",
        )
        .await;
        assert_eq!(
            packs,
            pairs(&[
                ("3D assets/Car Kit", "My cars"),
                ("3D assets/Car Kit/Models", "Models"),
                ("3D assets/Holiday Kit", "Holiday Kit"),
                ("Other/A", "A"),
                ("Other/B", "B"),
            ])
        );
        // A rerun writes nothing, and clearing every edit gives back the pass's own rows.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        run(&pool, "DELETE FROM pack_overrides").await;
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(derived_rows(&pool).await, before);
    }

    #[tokio::test]
    async fn the_pass_never_deletes_an_override_so_a_folder_that_comes_back_keeps_it() {
        let pool = memory_library_pool().await;
        for path in OVERRIDDEN {
            insert_path(&pool, path).await;
        }
        run(&pool, EDITS).await;
        rebuild(&pool, unmounted()).await.unwrap();
        let edited = derived_rows(&pool).await;
        let overrides = read_overrides(&pool).await.unwrap();

        // An update extracted over the library: every file goes, then comes back.
        run(&pool, "DELETE FROM assets").await;
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            rows(&pool, "SELECT path, name FROM folders").await,
            pairs(&[("", "")])
        );
        assert_eq!(read_overrides(&pool).await.unwrap(), overrides);
        for path in OVERRIDDEN {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(derived_rows(&pool).await, edited);
        assert_eq!(read_overrides(&pool).await.unwrap(), overrides);
    }

    /// Every asset's (path, preview status) and every preview job's (asset, status), by path.
    async fn previews(pool: &Pool<Sqlite>) -> (Vec<(String, String)>, Vec<(String, String)>) {
        let assets =
            sqlx::query_as("SELECT file_path, preview_status FROM assets ORDER BY file_path")
                .fetch_all(pool)
                .await
                .unwrap();
        let jobs =
            sqlx::query_as("SELECT asset_id, status FROM preview_jobs ORDER BY asset_id, status")
                .fetch_all(pool)
                .await
                .unwrap();
        (assets, jobs)
    }

    async fn add_job(pool: &Pool<Sqlite>, asset: &str, status: &str) {
        sqlx::query(
            "INSERT INTO preview_jobs (id, asset_id, status, created_at) VALUES (?, ?, ?, 0)",
        )
        .bind(format!("{asset}/{status}"))
        .bind(asset)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    }

    fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// Records `size` as what the pass last read of render `path`'s header, at the file's
    /// current size and mtime, so a pass takes it as current.
    pub(crate) async fn cache_render_size(pool: &Pool<Sqlite>, path: &str, size: (u32, u32)) {
        sqlx::query(
            "UPDATE assets SET render_width = ?, render_height = ?, render_read_bytes = size_bytes,
                 render_read_mtime = modified_at
             WHERE file_path = ?",
        )
        .bind(size.0)
        .bind(size.1)
        .bind(path)
        .execute(pool)
        .await
        .unwrap();
    }

    /// What `pool` records of render `path`'s header: width, height, and the size and mtime it
    /// was read at.
    pub(crate) async fn render_read(pool: &Pool<Sqlite>, path: &str) -> [Option<i64>; 4] {
        let row: (Option<i64>, Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT render_width, render_height, render_read_bytes, render_read_mtime
             FROM assets WHERE file_path = ?",
        )
        .bind(path)
        .fetch_one(pool)
        .await
        .unwrap();
        [row.0, row.1, row.2, row.3]
    }

    /// The items `commands::asset::pictured` finds in `pool`, by path.
    async fn pictured_items(pool: &Pool<Sqlite>) -> Vec<String> {
        sqlx::query_scalar(&format!(
            "SELECT file_path FROM assets a WHERE {} ORDER BY file_path",
            crate::commands::asset::pictured("a")
        ))
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// Writes a `width` x `height` PNG at `path`, making its folders.
    pub(crate) fn write_png(path: &Path, width: u32, height: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbaImage::new(width, height).save(path).unwrap();
    }

    #[tokio::test]
    async fn a_model_whose_render_is_too_small_is_queued_unless_it_has_a_thumbnail() {
        let pool = memory_library_pool().await;
        // Each model's render: Kenney's 64 px one, a wide one under 512 px tall, and one that
        // fits. `car` is new; `van` was previewed before its render came.
        let (car, van, bus, ship) = (
            "kit/Models/car.glb",
            "kit/Models/van.glb",
            "kit/Models/bus.glb",
            "kit/Models/ship.glb",
        );
        let renders = [
            ("kit/Previews/car.png", (64, 64)),
            ("kit/Previews/van.png", (1024, 300)),
            ("kit/Previews/bus.png", (512, 600)),
        ];
        for path in [car, bus, ship] {
            insert_with_preview(&pool, path, "none").await;
        }
        insert_with_preview(&pool, van, "done").await;
        for (path, size) in renders {
            insert_with_preview(&pool, path, "done").await;
            cache_render_size(&pool, path, size).await;
        }
        // `ship`'s render was never read: the pass reads it at the unmounted root and fails.
        insert_with_preview(&pool, "kit/Previews/ship.png", "done").await;
        rebuild(&pool, unmounted()).await.unwrap();

        // Every model still records its render, but only the bus's fits: it alone stays off the
        // queue. The van keeps its thumbnail and isn't rendered again.
        assert_eq!(
            derived_rows(&pool).await.bundled_previews,
            [bus, car, ship, van].map(|m| {
                let stem = m.rsplit_once('/').unwrap().1.replace(".glb", ".png");
                (m.to_string(), format!("kit/Previews/{stem}"))
            })
        );
        assert_eq!(
            previews(&pool).await.1,
            pairs(&[(car, "pending"), (ship, "pending")])
        );
        assert_eq!(
            previews(&pool)
                .await
                .0
                .into_iter()
                .filter(|(path, _)| path.ends_with(".glb"))
                .collect::<Vec<_>>(),
            pairs(&[
                (bus, "none"),
                (car, "pending"),
                (ship, "pending"),
                (van, "done")
            ])
        );
        assert_eq!(pictured_items(&pool).await, [bus]);
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);

        // Once the car's render fits, the car comes off the queue.
        cache_render_size(&pool, "kit/Previews/car.png", (512, 512)).await;
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(previews(&pool).await.1, pairs(&[(ship, "pending")]));
    }

    #[tokio::test]
    async fn a_blend_led_group_whose_render_is_too_small_gets_a_stand_in() {
        let pool = memory_library_pool().await;
        let (blend, obj, render) = (
            "kit/ship.blend",
            "kit/OBJ format/ship.obj",
            "kit/Previews/ship.png",
        );
        for path in [blend, obj, render] {
            insert_with_preview(&pool, path, "none").await;
        }
        cache_render_size(&pool, render, (64, 64)).await;
        rebuild(&pool, unmounted()).await.unwrap();
        // The `.blend` still records the render, but it is too small, so the OBJ stands in.
        assert_eq!(
            derived_rows(&pool).await.bundled_previews,
            [(blend.to_string(), render.to_string())]
        );
        assert_eq!(
            previews(&pool).await.1,
            pairs(&[(obj, "pending"), (render, "pending")])
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn the_pass_reads_a_renders_header_once_and_again_only_once_it_changes() {
        let root = tempfile::tempdir().unwrap();
        let (sedan, van) = ("kit/Previews/sedan.png", "kit/Previews/van.png");
        write_png(&root.path().join(sedan), 64, 64);
        write_png(&root.path().join(van), 64, 48);
        let pool = memory_library_pool().await;
        for path in [
            "kit/Models/sedan.glb",
            "kit/Models/van.glb",
            "kit/Models/tree.glb",
            sedan,
            van,
        ] {
            insert_path(&pool, path).await;
        }
        let first = pass(&pool, root.path()).await.unwrap();
        // Only the two renders are read, and each records its size and the read. Neither fits.
        assert_eq!(first.render_reads, 2);
        assert_eq!(pictured_items(&pool).await, [] as [&str; 0]);
        assert_eq!(
            render_read(&pool, sedan).await,
            [Some(64), Some(64), Some(1), Some(0)]
        );
        assert_eq!(
            render_read(&pool, van).await,
            [Some(64), Some(48), Some(1), Some(0)]
        );
        assert_eq!(
            pass(&pool, root.path()).await.unwrap(),
            PassRun {
                written: 0,
                render_reads: 0
            }
        );

        // The sedan's render grows to fit: once its row shows the change, the pass reads it
        // alone, and the sedan is pictured.
        write_png(&root.path().join(sedan), 600, 512);
        sqlx::query("UPDATE assets SET size_bytes = 2, modified_at = 7 WHERE file_path = ?")
            .bind(sedan)
            .execute(&pool)
            .await
            .unwrap();
        let grown = pass(&pool, root.path()).await.unwrap();
        assert_eq!(grown.render_reads, 1);
        assert_eq!(
            render_read(&pool, sedan).await,
            [Some(600), Some(512), Some(2), Some(7)]
        );
        assert_eq!(pictured_items(&pool).await, ["kit/Models/sedan.glb"]);
        assert_eq!(
            pass(&pool, root.path()).await.unwrap(),
            PassRun {
                written: 0,
                render_reads: 0
            }
        );
    }

    #[tokio::test]
    async fn an_unreadable_render_is_too_small_records_no_read_and_is_read_again() {
        let root = tempfile::tempdir().unwrap();
        let (model, render) = ("kit/Models/sedan.glb", "kit/Previews/sedan.png");
        let pool = memory_library_pool().await;
        insert_with_preview(&pool, model, "none").await;
        insert_path(&pool, render).await;
        // A render the pass read before, whose file has since changed and can't be read
        cache_render_size(&pool, render, (512, 512)).await;
        sqlx::query("UPDATE assets SET modified_at = 3 WHERE file_path = ?")
            .bind(render)
            .execute(&pool)
            .await
            .unwrap();

        // It counts as too small, so the model is queued, and it records no read.
        assert_eq!(pass(&pool, root.path()).await.unwrap().render_reads, 1);
        assert_eq!(render_read(&pool, render).await, [None; 4]);
        assert_eq!(
            derived_rows(&pool).await.bundled_previews,
            [(model.to_string(), render.to_string())]
        );
        assert_eq!(previews(&pool).await.1, pairs(&[(model, "pending")]));
        // The next pass tries it again, and writes nothing while it still can't be read.
        assert_eq!(
            pass(&pool, root.path()).await.unwrap(),
            PassRun {
                written: 0,
                render_reads: 1
            }
        );

        // Once it can be read and fits, the model shows it and comes off the queue.
        write_png(&root.path().join(render), 512, 512);
        assert_eq!(pass(&pool, root.path()).await.unwrap().render_reads, 1);
        assert_eq!(
            render_read(&pool, render).await,
            [Some(512), Some(512), Some(1), Some(3)]
        );
        assert_eq!(previews(&pool).await.1, []);
    }

    #[tokio::test]
    async fn the_preview_queue_keeps_to_main_items_and_files_on_their_own() {
        let pool = memory_library_pool().await;
        let (glb, fbx, obj, dae) = (
            "kit/GLB format/rock.glb",
            "kit/FBX format/rock.fbx",
            "kit/OBJ format/rock.obj",
            "kit/DAE format/rock.dae",
        );
        // As an index run leaves them: every model waits for a preview, except the OBJ, whose
        // job a worker is running, and the DAE, which already has its thumbnail.
        for path in [glb, fbx, obj] {
            insert_with_preview(&pool, path, "pending").await;
        }
        insert_path(&pool, dae).await;
        add_job(&pool, glb, "pending").await;
        add_job(&pool, fbx, "queued").await;
        add_job(&pool, fbx, "fallback").await;
        add_job(&pool, obj, "processing").await;

        // 6 folders, 4 group ids, and the FBX and the OBJ, which go back to `none`. The FBX
        // loses its waiting jobs, while the OBJ's running job and the DAE's thumbnail stay.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 12);
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[
                    (dae, "done"),
                    (fbx, "none"),
                    (glb, "pending"),
                    (obj, "none")
                ]),
                pairs(&[(glb, "pending"), (obj, "processing")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);

        // Without the GLB, the FBX leads the group and gets a job of its own.
        sqlx::query("DELETE FROM assets WHERE id = ?")
            .bind(glb)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM preview_jobs WHERE asset_id = ?")
            .bind(glb)
            .execute(&pool)
            .await
            .unwrap();
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[(dae, "done"), (fbx, "pending"), (obj, "none")]),
                pairs(&[(fbx, "pending"), (obj, "processing")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn an_lod_groups_members_leave_the_queue_and_a_stand_in_is_its_lowest_level() {
        let paths = [
            "Kit/Tree_LOD0.glb",
            "Kit/Tree_LOD1.glb",
            "Kit/Tree_LOD1.fbx",
        ];
        assert_eq!(groups_of(&paths), [paths.to_vec()]);
        let pool = memory_library_pool().await;
        for path in paths {
            insert_with_preview(&pool, path, "pending").await;
            add_job(&pool, path, "pending").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[
                    (paths[0], "pending"),
                    (paths[2], "none"),
                    (paths[1], "none")
                ]),
                pairs(&[(paths[0], "pending")]),
            )
        );

        // The `.blend` leads, so the lowest level stands in, whatever the other levels' formats
        let paths = ["Kit/Bob.blend", "Kit/Bob_LOD2.glb", "Kit/Bob_LOD1.obj"];
        assert_eq!(groups_of(&paths), [vec![paths[0], paths[1], paths[2]]]);
        let pool = memory_library_pool().await;
        insert_with_preview(&pool, paths[0], "none").await;
        for path in &paths[1..] {
            insert_with_preview(&pool, path, "pending").await;
            add_job(&pool, path, "pending").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(previews(&pool).await.1, pairs(&[(paths[2], "pending")]));
    }

    #[tokio::test]
    async fn a_group_led_by_a_blend_keeps_its_best_previewable_member_queued() {
        // No glTF or FBX: the `.blend` leads (D12), and no preview reads it
        let paths = [
            "Ships/Bob/Blend/Bob.blend",
            "Ships/Bob/OBJ/Bob.obj",
            "Ships/Bob/DAE/Bob.dae",
        ];
        assert_eq!(groups_of(&paths), [paths.to_vec()]);
        let pool = memory_library_pool().await;
        insert_with_preview(&pool, paths[0], "none").await;
        for path in &paths[1..] {
            insert_with_preview(&pool, path, "pending").await;
            add_job(&pool, path, "pending").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        // The OBJ ranks before the DAE, so it stands in, and the DAE comes off the queue
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[
                    (paths[0], "none"),
                    (paths[2], "none"),
                    (paths[1], "pending")
                ]),
                pairs(&[(paths[1], "pending")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_new_blend_and_obj_pair_queues_the_obj() {
        let pool = memory_library_pool().await;
        let (blend, obj) = ("kit/Blend/rock.blend", "kit/OBJ/rock.obj");
        insert_with_preview(&pool, blend, "none").await;
        insert_with_preview(&pool, obj, "none").await;
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(previews(&pool).await.1, pairs(&[(obj, "pending")]));
    }

    #[tokio::test]
    async fn a_blend_led_group_with_a_render_gets_no_stand_in_until_the_render_goes() {
        let pool = memory_library_pool().await;
        let (blend, obj, render) = (
            "kit/ship.blend",
            "kit/OBJ format/ship.obj",
            "kit/Previews/ship.png",
        );
        for path in [blend, obj, render] {
            insert_with_preview(&pool, path, "none").await;
        }
        cache_render_size(&pool, render, (512, 512)).await;
        rebuild(&pool, unmounted()).await.unwrap();
        // The `.blend` leads and shows the render, which fits, so the OBJ stands in for nothing.
        assert_eq!(
            derived_rows(&pool).await.bundled_previews,
            [(blend.to_string(), render.to_string())]
        );
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[(obj, "none"), (render, "pending"), (blend, "none")]),
                pairs(&[(render, "pending")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);

        // Without the render, the OBJ is queued as the group's stand-in.
        sqlx::query("DELETE FROM assets WHERE id = ?")
            .bind(render)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM preview_jobs WHERE asset_id = ?")
            .bind(render)
            .execute(&pool)
            .await
            .unwrap();
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(previews(&pool).await.1, pairs(&[(obj, "pending")]));
    }

    #[tokio::test]
    async fn a_file_on_its_own_needing_no_preview_gets_no_job() {
        let pool = memory_library_pool().await;
        for path in ["kit/rock.blend", "kit/notes.md", "kit/a/tree.glb"] {
            insert_with_preview(&pool, path, "none").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        // Only the GLB takes a preview.
        assert_eq!(
            previews(&pool).await.1,
            pairs(&[("kit/a/tree.glb", "pending")])
        );
    }

    #[tokio::test]
    async fn the_preview_queue_skips_members_and_models_with_a_bundled_preview() {
        let pool = memory_library_pool().await;
        let (glb, fbx, render) = (
            "kit/Models/GLB format/sedan.glb",
            "kit/Models/FBX format/sedan.fbx",
            "kit/Previews/sedan.png",
        );
        let (truck_glb, truck_fbx) = (
            "kit/Models/GLB format/truck.glb",
            "kit/Models/FBX format/truck.fbx",
        );
        // As a first index leaves them: nothing queued yet, except the sedan's GLB, which an
        // older build queued.
        for path in [glb, fbx, render, truck_glb, truck_fbx] {
            insert_with_preview(&pool, path, "none").await;
        }
        sqlx::query("UPDATE assets SET preview_status = 'pending' WHERE id = ?")
            .bind(glb)
            .execute(&pool)
            .await
            .unwrap();
        add_job(&pool, glb, "pending").await;
        cache_render_size(&pool, render, (1024, 512)).await;
        rebuild(&pool, unmounted()).await.unwrap();
        // The sedan shows its render, which fits, so neither of its files is queued, and the
        // render is, for its card. The truck has no render, so its GLB is queued and its FBX isn't.
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[
                    (fbx, "none"),
                    (truck_fbx, "none"),
                    (glb, "none"),
                    (truck_glb, "pending"),
                    (render, "pending"),
                ]),
                pairs(&[(truck_glb, "pending"), (render, "pending")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);

        // Without its GLB, the truck's FBX leads with no picture and gets a job. Without its
        // render, the sedan's GLB does.
        for path in [truck_glb, render] {
            sqlx::query("DELETE FROM assets WHERE id = ?")
                .bind(path)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM preview_jobs WHERE asset_id = ?")
                .bind(path)
                .execute(&pool)
                .await
                .unwrap();
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[(fbx, "none"), (truck_fbx, "pending"), (glb, "pending")]),
                pairs(&[(truck_fbx, "pending"), (glb, "pending")]),
            )
        );
        assert_eq!(derived_rows(&pool).await.bundled_previews, []);
    }

    #[tokio::test]
    async fn a_stack_is_one_group_whose_main_item_alone_stays_queued() {
        let (default, double, vector) = (
            "UI Pack/PNG/Blue/Default/button.png",
            "UI Pack/PNG/Blue/Double/button.png",
            "UI Pack/Vector/Blue/button.svg",
        );
        let pool = memory_library_pool().await;
        for path in [default, double, vector] {
            insert_with_preview(&pool, path, "pending").await;
            add_job(&pool, path, "pending").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        let rows = derived_rows(&pool).await;
        let main = Some(default.to_string());
        assert_eq!(
            rows.groups,
            [default, double, vector].map(|path| (path.to_string(), main.clone()))
        );
        assert_eq!(rows, fresh_pass(&[default, double, vector]).await);
        assert_eq!(
            previews(&pool).await,
            (
                pairs(&[(default, "pending"), (double, "none"), (vector, "none")]),
                pairs(&[(default, "pending")]),
            )
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_model_whose_only_render_the_webview_cant_display_keeps_its_preview_job() {
        let pool = memory_library_pool().await;
        let (glb, render) = ("kit/rock.glb", "kit/Renders/rock.dds");
        for path in [glb, render] {
            insert_with_preview(&pool, path, "none").await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(derived_rows(&pool).await.bundled_previews, []);
        // The DDS takes no preview, so only the model is queued.
        assert_eq!(previews(&pool).await.1, pairs(&[(glb, "pending")]));
    }

    #[tokio::test]
    async fn a_render_is_recorded_once_and_the_rerun_writes_nothing() {
        let paths = [
            "kit/Models/GLB format/sedan.glb",
            "kit/Models/OBJ format/sedan.obj",
            "kit/Previews/sedan.png",
        ];
        let pool = memory_library_pool().await;
        for path in paths {
            insert_path(&pool, path).await;
        }
        // 6 folders, the render's role, 2 group ids and the GLB's bundled preview
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 10);
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        assert_eq!(
            derived_rows(&pool).await.bundled_previews,
            [(paths[0].to_string(), paths[2].to_string())]
        );
    }

    /// The pack info `pool` holds for folder `path`.
    async fn stored_pack(pool: &Pool<Sqlite>, path: &str) -> PackInfo {
        let (json,): (Option<String>,) =
            sqlx::query_as("SELECT pack_json FROM folders WHERE path = ?")
                .bind(path)
                .fetch_one(pool)
                .await
                .unwrap();
        parse_pack(json.as_deref()).expect("pack_json holds pack info")
    }

    #[tokio::test]
    async fn the_pass_reads_a_packs_license_and_rereads_it_only_once_it_changes() {
        let root = tempfile::tempdir().unwrap();
        let license = root.path().join("kit/License.txt");
        std::fs::create_dir_all(license.parent().unwrap()).unwrap();
        std::fs::write(&license, KENNEY_LICENSE).unwrap();
        let pool = memory_library_pool().await;
        for path in ["kit/License.txt", "kit/Preview.png", "kit/Models/sedan.glb"] {
            insert_path(&pool, path).await;
        }

        // Unreadable, the license names nothing and records no read.
        rebuild(&pool, unmounted()).await.unwrap();
        let unread = stored_pack(&pool, "kit").await;
        assert_eq!(unread.name, "kit");
        assert_eq!(unread.cover.as_deref(), Some("kit/Preview.png"));
        assert_eq!(unread.license.as_ref().map(|l| l.size_bytes), Some(0));

        rebuild(&pool, root.path()).await.unwrap();
        let read = stored_pack(&pool, "kit").await;
        assert_eq!(read.name, "Car Kit");
        let file = read.license.unwrap();
        assert_eq!(file.text, parse_license(KENNEY_LICENSE));
        assert_eq!((file.parser, file.size_bytes), (LICENSE_PARSER, 1));

        // An unchanged row means an unchanged file: the pass doesn't read it again, even when
        // the file can't be read at all.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        assert_eq!(
            stored_pack(&pool, "kit").await.license.unwrap().text,
            file.text
        );
        std::fs::write(
            &license,
            "Space Kit (1.2)\nby Kenney Vleugels (Kenney.nl)\n",
        )
        .unwrap();
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 0);
        assert_eq!(stored_pack(&pool, "kit").await.name, "Car Kit");
        sqlx::query("UPDATE assets SET modified_at = 5 WHERE file_path = 'kit/License.txt'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        assert_eq!(stored_pack(&pool, "kit").await.name, "Space Kit");
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 0);

        // Changed again but unreadable, as on a share that dropped: the pack keeps its name, and
        // records no read, so the next pass reads the file once it can.
        sqlx::query("UPDATE assets SET modified_at = 6 WHERE file_path = 'kit/License.txt'")
            .execute(&pool)
            .await
            .unwrap();
        rebuild(&pool, unmounted()).await.unwrap();
        let dropped = stored_pack(&pool, "kit").await;
        assert_eq!(dropped.name, "Space Kit");
        let file = dropped.license.unwrap();
        assert_eq!(
            (
                file.text.header.map(|h| h.name),
                file.parser,
                file.size_bytes,
                file.modified_at
            ),
            (Some("Space Kit".to_string()), 0, 0, 0)
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        std::fs::write(&license, "Car Kit (3.2)\nby Kenney Vleugels (Kenney.nl)\n").unwrap();
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        let back = stored_pack(&pool, "kit").await;
        assert_eq!(back.name, "Car Kit");
        assert_eq!(back.license.map(|l| l.modified_at), Some(6));
    }

    #[tokio::test]
    async fn a_license_read_by_an_older_parser_is_read_again_once() {
        let root = tempfile::tempdir().unwrap();
        let license = root.path().join("kit/License.txt");
        std::fs::create_dir_all(license.parent().unwrap()).unwrap();
        std::fs::write(&license, KENNEY_LICENSE).unwrap();
        let pool = memory_library_pool().await;
        insert_path(&pool, "kit/License.txt").await;
        rebuild(&pool, root.path()).await.unwrap();
        // The pack info a pass before `LicenseFile::parser` wrote, from the same file
        sqlx::query(
            r#"UPDATE folders SET pack_json = '{"name":"Car Kit","cover":null,"license":{"path":"kit/License.txt","headerName":"Car Kit","sizeBytes":1,"modifiedAt":0}}' WHERE path = 'kit'"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        // Its name reads as a header with no version or author.
        let legacy = LicenseText {
            kind: LicenseKind::Unknown,
            header: Some(PackHeader {
                name: "Car Kit".to_string(),
                version: None,
                author: None,
            }),
        };
        assert_eq!(
            stored_pack(&pool, "kit").await.license.unwrap().text,
            legacy
        );

        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        let file = stored_pack(&pool, "kit").await.license.unwrap();
        assert_eq!(
            (file.text, file.parser),
            (parse_license(KENNEY_LICENSE), LICENSE_PARSER)
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn an_older_license_that_cant_be_read_again_keeps_its_name() {
        let pool = memory_library_pool().await;
        insert_path(&pool, "kit/License.txt").await;
        rebuild(&pool, unmounted()).await.unwrap();
        // The pack info a pass before `LicenseFile::parser` wrote
        sqlx::query(
            r#"UPDATE folders SET pack_json = '{"name":"Car Kit","cover":null,"license":{"path":"kit/License.txt","headerName":"Car Kit","sizeBytes":1,"modifiedAt":0}}' WHERE path = 'kit'"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        // The reread fails: the pack keeps its name, and records no read, so it is tried again.
        rebuild(&pool, unmounted()).await.unwrap();
        let pack = stored_pack(&pool, "kit").await;
        assert_eq!(pack.name, "Car Kit");
        let license = pack.license.unwrap();
        assert_eq!(
            (
                license.text.header.map(|h| h.name),
                license.parser,
                license.size_bytes
            ),
            (Some("Car Kit".to_string()), 0, 0)
        );
    }

    /// A `PackageMeta` with `title` and `image`.
    fn meta(title: Option<&str>, image: Option<&str>) -> PackageMeta {
        PackageMeta {
            title: title.map(str::to_string),
            image: image.map(str::to_string),
            ..PackageMeta::default()
        }
    }

    /// `derive` of `paths` with your `overrides`, where each `datapackage.json` says what
    /// `packages` gives for its path, else nothing, and no license file says anything. Also
    /// returns the `datapackage.json` paths it asked for, in order.
    fn derive_packaged(
        paths: &[&str],
        overrides: &Overrides,
        packages: &[(&str, PackageMeta)],
    ) -> (Structure, Vec<String>) {
        let mut asked = Vec::new();
        let structure = super::derive(
            paths.iter().map(|p| (*p, 1)),
            overrides,
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |path| {
                asked.push(path.to_string());
                let found = packages.iter().find(|(p, _)| *p == path);
                found.map(|(_, m)| m.clone()).unwrap_or_default()
            },
            |_| None,
        );
        (structure, asked)
    }

    #[test]
    fn a_package_gives_its_title_and_its_image_joined_to_its_folder() {
        let file = br#"{
            "$schema": "https://datapackage.org/profiles/2.0/datapackage.json",
            "name": "polygon-city-pack",
            "title": "  POLYGON - City Pack  ",
            "image": "Previews/My Cover.png",
            "resources": [{ "name": "car.fbx", "path": "Models/car.fbx" }]
        }"#;
        assert_eq!(
            parse_package("Unity/City/datapackage.json", file),
            Ok(meta(
                Some("POLYGON - City Pack"),
                Some("Unity/City/Previews/My Cover.png")
            ))
        );
        // A file at the library root, with a byte order mark
        let bom = [b"\xEF\xBB\xBF".as_slice(), br#"{"image": "cover.png"}"#].concat();
        assert_eq!(
            parse_package("datapackage.json", &bom),
            Ok(meta(None, Some("cover.png")))
        );
        // Empty and wrong-typed fields are left out on their own.
        for (json, expected) in [
            ("{}", meta(None, None)),
            (r#"{"title": " ", "image": ""}"#, meta(None, None)),
            (
                r#"{"title": 3, "image": "a.png"}"#,
                meta(None, Some("kit/a.png")),
            ),
            (
                r#"{"title": "Kit", "image": ["a.png"]}"#,
                meta(Some("Kit"), None),
            ),
        ] {
            assert_eq!(
                parse_package("kit/datapackage.json", json.as_bytes()),
                Ok(expected),
                "{json}"
            );
        }
    }

    #[test]
    fn a_package_that_isnt_a_utf8_json_object_is_ignored_with_a_reason() {
        for (bytes, reason) in [
            (b"{\"title\": ".as_slice(), "invalid JSON"),
            (b"[]".as_slice(), "not a JSON object"),
            (b"\"text\"".as_slice(), "not a JSON object"),
            (b"{\"title\": \"\xff\xfe\"}".as_slice(), "not UTF-8"),
        ] {
            let parsed = parse_package("kit/datapackage.json", bytes);
            assert!(
                parsed.as_ref().is_err_and(|e| e.starts_with(reason)),
                "{parsed:?} for {}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn a_package_image_must_be_a_safe_relative_path() {
        for image in [
            "../x.png",
            "/x.png",
            ".hidden/x.png",
            "./x.png",
            "a/../b.png",
            "a\\b.png",
            "a//b.png",
            "a/",
            "https://example.com/x.png",
            "ftp://example.com/x.png",
        ] {
            let json = serde_json::json!({ "title": "Kit", "image": image }).to_string();
            assert_eq!(
                parse_package("kit/datapackage.json", json.as_bytes()),
                Ok(meta(Some("Kit"), None)),
                "{image}"
            );
        }
    }

    /// What `datapackage.json` in folder `kit` says, from `json`.
    fn parsed(json: serde_json::Value) -> PackageMeta {
        parse_package("kit/datapackage.json", json.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn the_unity_example_gives_its_title_publisher_and_eula_and_nothing_else() {
        let file = br#"{
          "$schema": "https://datapackage.org/profiles/2.0/datapackage.json",
          "name": "polygon-city-pack-art-by-synty",
          "title": "POLYGON - City Pack - Art by Synty",
          "contributors": [
            { "title": "Synty Studios", "roles": ["publisher"] }
          ],
          "licenses": [
            {
              "name": "LicenseRef-Unity-Asset-Store-EULA",
              "title": "Standard Unity Asset Store EULA",
              "path": "https://unity.com/legal/as-terms"
            }
          ],
          "resources": [
            { "name": "characters.fbx", "path": "Assets/Synty/PolygonCity/Models/Characters.fbx" }
          ]
        }"#;
        assert_eq!(
            parse_package("Unity/POLYGON City Pack/datapackage.json", file),
            Ok(PackageMeta {
                title: Some("POLYGON - City Pack - Art by Synty".into()),
                publisher: Some("Synty Studios".into()),
                licenses: vec![PackageLicense {
                    kind: LicenseKind::Unknown,
                    id: Some("LicenseRef-Unity-Asset-Store-EULA".into()),
                    title: Some("Standard Unity Asset Store EULA".into()),
                    file_path: None,
                    url: Some("https://unity.com/legal/as-terms".into()),
                }],
                ..PackageMeta::default()
            })
        );
    }

    #[test]
    fn a_full_package_gives_every_field_and_a_partial_one_only_its_own() {
        let full = parsed(serde_json::json!({
            "title": "Kit",
            "version": " 1.2.0 ",
            "image": "cover.png",
            "homepage": "https://example.com/home",
            "contributors": [
                { "title": "Ann", "roles": ["author"] },
                { "title": "Studio", "roles": ["publisher"] },
                { "title": "Bob", "roles": ["author", "maintainer"] },
                { "title": "Other Studio", "roles": ["publisher"] },
            ],
            "sources": [
                { "title": "Mail", "path": "mailto:a@example.com" },
                { "title": "Store", "path": "https://store.example.com/kit" },
                { "path": "https://second.example.com" },
            ],
            "licenses": [{ "name": "CC-BY-4.0", "path": "Docs/LICENSE.txt" }],
        }));
        assert_eq!(
            full,
            PackageMeta {
                title: Some("Kit".into()),
                image: Some("kit/cover.png".into()),
                version: Some("1.2.0".into()),
                publisher: Some("Studio".into()),
                authors: vec!["Ann".into(), "Bob".into()],
                source_url: Some("https://store.example.com/kit".into()),
                licenses: vec![PackageLicense {
                    kind: LicenseKind::CcBy,
                    id: Some("CC-BY-4.0".into()),
                    title: None,
                    file_path: Some("kit/Docs/LICENSE.txt".into()),
                    url: None,
                }],
            }
        );
        // The homepage counts only without an http(s) source, and must be http(s) itself.
        let source = |json| parsed(json).source_url;
        assert_eq!(
            source(serde_json::json!({ "homepage": "http://example.com" })),
            Some("http://example.com".into())
        );
        assert_eq!(
            source(serde_json::json!({
                "sources": [{ "path": "ftp://example.com/kit" }, "https://not-an-object"],
                "homepage": "https://example.com"
            })),
            Some("https://example.com".into())
        );
        assert_eq!(
            source(serde_json::json!({ "homepage": "javascript:alert(1)" })),
            None
        );
        // A file with only a title leaves every other field empty.
        assert_eq!(
            parsed(serde_json::json!({ "title": "Kit" })),
            meta(Some("Kit"), None)
        );
    }

    #[test]
    fn contributors_count_by_their_publisher_and_author_roles_ignoring_case() {
        let people = |contributors: serde_json::Value| {
            let meta = parsed(serde_json::json!({ "contributors": contributors }));
            (meta.publisher, meta.authors)
        };
        let named = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            people(serde_json::json!([
                // `roles` beats `role`
                { "title": "A", "roles": ["Author"], "role": "publisher" },
                // The v1 `role` alone
                { "title": "P", "role": "PUBLISHER" },
                // Both roles count as both
                { "title": "Both", "roles": ["publisher", "author"] },
                // Other roles, no role and an empty `roles` are ignored.
                { "title": "C", "roles": ["creator"] },
                { "title": "M", "role": "maintainer" },
                { "title": "N" },
                { "title": "E", "roles": [], "role": "author" },
                // A name from `givenName` and `familyName`, or either alone
                { "givenName": "Ada", "familyName": "Lovelace", "roles": ["author"] },
                { "familyName": "Hopper", "roles": ["author"] },
                // No name, or not an object: skipped
                { "roles": ["author"] },
                { "title": " ", "roles": ["author"] },
                "Someone",
            ])),
            (
                Some("P".into()),
                named(&["A", "Both", "Ada Lovelace", "Hopper"])
            )
        );
    }

    #[test]
    fn a_wrong_typed_field_drops_only_itself() {
        let base = serde_json::json!({
            "title": "Kit",
            "version": "1.0",
            "contributors": [{ "title": "Studio", "roles": ["publisher"] }],
            "licenses": [{ "name": "MIT" }],
        });
        let with = |key: &str, value: serde_json::Value| {
            let mut json = base.clone();
            json[key] = value;
            parsed(json)
        };
        let whole = parsed(base.clone());
        assert_eq!(
            with("version", serde_json::json!(3)),
            PackageMeta {
                version: None,
                ..whole.clone()
            }
        );
        assert_eq!(
            with("contributors", serde_json::json!({})),
            PackageMeta {
                publisher: None,
                ..whole.clone()
            }
        );
        assert_eq!(
            with("licenses", serde_json::json!("MIT")),
            PackageMeta {
                licenses: vec![],
                ..whole.clone()
            }
        );
        // A `roles` that isn't an array of strings falls back to `role`.
        for roles in [
            serde_json::json!("author"),
            serde_json::json!(["author", 3]),
            serde_json::json!({}),
        ] {
            let contributors = serde_json::json!([
                { "title": "Studio", "roles": roles, "role": "publisher" }
            ]);
            assert_eq!(with("contributors", contributors), whole, "{roles}");
        }
    }

    #[test]
    fn spdx_ids_map_to_license_kinds_as_whole_ids_ignoring_case() {
        for (id, kind) in [
            ("CC0-1.0", LicenseKind::Cc0),
            ("cc0-1.0", LicenseKind::Cc0),
            ("CC-BY-4.0", LicenseKind::CcBy),
            ("cc-by-4.0", LicenseKind::CcBy),
            ("CC-BY-3.0-US", LicenseKind::CcBy),
            ("CC-BY-2.5", LicenseKind::CcBy),
            ("CC-BY-SA-4.0", LicenseKind::CcBySa),
            ("CC-BY-SA-3.0-AT", LicenseKind::CcBySa),
            ("MIT", LicenseKind::Mit),
            ("mit", LicenseKind::Mit),
            ("Apache-2.0", LicenseKind::Apache2),
            ("OFL-1.0", LicenseKind::Ofl),
            ("OFL-1.1", LicenseKind::Ofl),
            ("OFL-1.1-RFN", LicenseKind::Ofl),
            ("OFL-1.0-no-RFN", LicenseKind::Ofl),
            ("CC-BY-NC-4.0", LicenseKind::Unknown),
            ("CC-BY-ND-4.0", LicenseKind::Unknown),
            ("CC-BY-NC-SA-4.0", LicenseKind::Unknown),
            ("CC-BY-", LicenseKind::Unknown),
            ("CC-BY", LicenseKind::Unknown),
            ("CC0", LicenseKind::Unknown),
            ("MIT-0", LicenseKind::Unknown),
            ("Apache-1.1", LicenseKind::Unknown),
            ("OFL-1.1-RFN-extra", LicenseKind::Unknown),
            ("GPL-3.0-only", LicenseKind::Unknown),
            ("MIT OR Apache-2.0", LicenseKind::Unknown),
            ("CC-BY-4.0 AND MIT", LicenseKind::Unknown),
            ("(MIT)", LicenseKind::Unknown),
            ("LicenseRef-Unity-Asset-Store-EULA", LicenseKind::Unknown),
        ] {
            assert_eq!(spdx_kind(id), kind, "{id}");
        }
    }

    /// A license entry with `id`, a file path and a URL, and no title.
    fn entry(id: Option<&str>, file_path: Option<&str>, url: Option<&str>) -> PackageLicense {
        PackageLicense {
            kind: id.map_or(LicenseKind::Unknown, spdx_kind),
            id: id.map(str::to_string),
            title: None,
            file_path: file_path.map(str::to_string),
            url: url.map(str::to_string),
        }
    }

    #[test]
    fn a_package_keeps_each_license_entry_with_a_name_or_a_usable_path_in_order() {
        let licenses = |licenses: serde_json::Value| {
            parsed(serde_json::json!({ "licenses": licenses })).licenses
        };
        assert_eq!(
            licenses(serde_json::json!([
                "MIT",
                { "title": "No name or path" },
                { "name": " ", "path": "" },
                { "path": "ftp://example.com/LICENSE" },
                { "path": "../LICENSE.txt" },
                { "path": "LICENSE.md" },
                { "path": "HTTPS://example.com/terms" },
                { "name": "CC0-1.0" },
                { "name": "MIT" },
            ])),
            [
                entry(None, Some("kit/LICENSE.md"), None),
                entry(None, None, Some("HTTPS://example.com/terms")),
                entry(Some("CC0-1.0"), None, None),
                entry(Some("MIT"), None, None),
            ]
        );
        // A name with an unusable path keeps its name.
        for path in [
            "../x.txt",
            "/x.txt",
            ".hidden/x.txt",
            "a/../b.txt",
            "a\\b.txt",
            "ftp://example.com/x.txt",
            "file:///etc/passwd",
            "https://",
        ] {
            assert_eq!(
                licenses(serde_json::json!([{ "name": "MIT", "path": path }])),
                [entry(Some("MIT"), None, None)],
                "{path}"
            );
        }
    }

    /// The license `derive` shows for pack `kit`, whose `datapackage.json` names `licenses`,
    /// with `paths` indexed beside it. Also checks that the cached read keeps every entry as the
    /// file wrote it.
    fn shown_license(paths: &[&str], licenses: Vec<PackageLicense>) -> Option<PackageLicense> {
        let file = "kit/datapackage.json";
        let package = PackageMeta {
            licenses: licenses.clone(),
            ..PackageMeta::default()
        };
        let all: Vec<&str> = [file, "kit/a.glb"].iter().chain(paths).copied().collect();
        let (structure, _) = derive_packaged(&all, &Overrides::new(), &[(file, package)]);
        let stored = info(&structure, "kit").package.clone().unwrap();
        assert_eq!(stored.meta.licenses, licenses);
        stored.license
    }

    #[test]
    fn a_package_license_file_counts_only_as_an_indexed_doc_in_the_pack() {
        let document = |paths: &[&str], path: &str| {
            let named = shown_license(paths, vec![entry(Some("MIT"), Some(path), None)]);
            named.expect("a named entry is shown").file_path
        };
        for path in ["kit/LICENSE.txt", "kit/Docs/License.PDF", "kit/terms.md"] {
            assert_eq!(document(&[path], path).as_deref(), Some(path));
        }
        // An indexed file that isn't a doc, or a file that isn't indexed, is ignored.
        let ignored = [
            "kit/Models/rock.fbx",
            "kit/terms.svg",
            "kit/datapackage.json",
            "kit/install.sh",
            "kit/tool.desktop",
            "kit/Tool.AppImage",
            "kit/terms.html",
            "kit/eula.rtf",
            "kit/LICENSE",
        ];
        for path in ignored {
            assert_eq!(document(&[path], path), None, "{path}");
        }
        assert_eq!(document(&[], "kit/gone.txt"), None);

        // A nameless entry whose path doesn't count is skipped for the next one, and with none
        // left the file shows no license.
        for path in ignored.iter().chain(&["kit/gone.txt"]) {
            let nameless = entry(None, Some(path), None);
            assert_eq!(
                shown_license(
                    &ignored,
                    vec![nameless.clone(), entry(Some("MIT"), None, None)]
                ),
                Some(entry(Some("MIT"), None, None)),
                "{path}"
            );
            assert_eq!(shown_license(&ignored, vec![nameless]), None, "{path}");
        }
        // A nameless entry with an indexed doc or a URL counts.
        let doc = entry(None, Some("kit/terms.md"), None);
        let url = entry(None, None, Some("https://example.com/terms"));
        for first in [doc, url] {
            let mit = entry(Some("MIT"), None, None);
            assert_eq!(
                shown_license(&["kit/terms.md"], vec![first.clone(), mit]),
                Some(first)
            );
        }
    }

    #[test]
    fn a_folder_holding_a_datapackage_json_is_a_pack_named_by_its_title() {
        for file in ["Unity/City/datapackage.json", "Unity/City/DataPackage.JSON"] {
            let paths = [
                file,
                "Unity/City/Assets/Models/car.fbx",
                "Unity/City/Assets/Models/house.fbx",
            ];
            let packages = [(file, meta(Some("POLYGON City"), None))];
            let (structure, asked) = derive_packaged(&paths, &Overrides::new(), &packages);
            assert_eq!(asked, [file]);
            assert_eq!(packs(&structure), ["Unity/City"]);
            let city = info(&structure, "Unity/City");
            assert_eq!(city.name, "POLYGON City");
            assert_eq!(
                city.package,
                Some(PackageFile {
                    path: file.to_string(),
                    meta: meta(Some("POLYGON City"), None),
                    license: None,
                    parser: 0,
                    size_bytes: 0,
                    modified_at: 0,
                })
            );
            // The file is a hidden doc, counted under Documents.
            assert_eq!(
                structure.roles,
                [Some(SupportRole::Doc), None, None],
                "{file}"
            );
            assert_eq!(
                city.kinds,
                BTreeMap::from([("3d_model".to_string(), 2), ("document".to_string(), 1)])
            );
            let unity = &structure.folders["Unity"];
            assert_eq!((unity.item_count, unity.hidden_count), (2, 1));
        }
    }

    #[test]
    fn a_packs_name_is_yours_then_its_title_then_its_license_header_then_its_folder() {
        let named = |paths: &[&str], package: PackageMeta, yours: Option<&str>| {
            let edit = PackOverride {
                name: yours.map(str::to_string),
                ..PackOverride::default()
            };
            let structure = super::derive(
                paths.iter().map(|p| (*p, 1)),
                &Overrides::from([("kit".to_string(), edit)]),
                &UnityMaterials::new(),
                |_| kenney("Header Kit", LicenseKind::Cc0),
                |_| package.clone(),
                |_| None,
            );
            info(&structure, "kit").name.clone()
        };
        let paths = ["kit/datapackage.json", "kit/License.txt", "kit/a.glb"];
        let titled = meta(Some("Title Kit"), None);
        assert_eq!(named(&paths, titled.clone(), Some("Mine")), "Mine");
        assert_eq!(named(&paths, titled.clone(), Some("")), "Title Kit");
        assert_eq!(named(&paths, titled, None), "Title Kit");
        assert_eq!(named(&paths, meta(None, None), None), "Header Kit");
        let unlicensed = ["kit/datapackage.json", "kit/a.glb"];
        assert_eq!(named(&unlicensed, meta(None, None), None), "kit");
    }

    #[test]
    fn a_packs_cover_is_yours_then_its_image_then_its_preview() {
        let file = "kit/datapackage.json";
        let paths = [
            file,
            "kit/Preview.png",
            "kit/Art/cover.png",
            "kit/Art/mine.png",
            "kit/Art/notes.txt",
            "kit/a.glb",
            "other/x.png",
        ];
        let cover = |image: PackageMeta, yours: Option<&str>| {
            let edit = PackOverride {
                cover_path: yours.map(str::to_string),
                ..PackOverride::default()
            };
            let overrides = Overrides::from([("kit".to_string(), edit)]);
            let (structure, _) = derive_packaged(&paths, &overrides, &[(file, image)]);
            let cover = info(&structure, "kit").cover.clone().unwrap();
            // The image stays visible, and the gallery holds only the `Preview*` image.
            assert_eq!(structure.roles[2], None);
            assert_eq!(info(&structure, "kit").gallery, ["kit/Preview.png"]);
            cover
        };
        let image = || meta(None, Some("kit/Art/cover.png"));
        assert_eq!(cover(image(), None), "kit/Art/cover.png");
        assert_eq!(cover(image(), Some("kit/Art/mine.png")), "kit/Art/mine.png");
        assert_eq!(
            cover(image(), Some("kit/Art/gone.png")),
            "kit/Art/cover.png"
        );
        // An image outside the pack, not indexed, not an image, or a URL is ignored.
        let url = parse_package(file, br#"{"image": "https://example.com/c.png"}"#).unwrap();
        for ignored in [
            meta(None, Some("other/x.png")),
            meta(None, Some("kit/Art/gone.png")),
            meta(None, Some("kit/Art/notes.txt")),
            url,
        ] {
            assert_eq!(
                cover(ignored.clone(), None),
                "kit/Preview.png",
                "{ignored:?}"
            );
        }
    }

    #[test]
    fn a_package_above_two_license_packs_makes_three_packs_that_share_nothing() {
        let outer = "Bundle/datapackage.json";
        let paths = [
            outer,
            "Bundle/A/License.txt",
            "Bundle/A/a.glb",
            "Bundle/B/License.txt",
            "Bundle/B/b.glb",
        ];
        let packages = [(outer, meta(Some("Mega Bundle"), Some("Bundle/A/a.png")))];
        let (structure, asked) = derive_packaged(&paths, &Overrides::new(), &packages);
        assert_eq!(asked, [outer]);
        assert_eq!(packs(&structure), ["Bundle", "Bundle/A", "Bundle/B"]);
        assert_eq!(info(&structure, "Bundle").name, "Mega Bundle");
        for inner in ["A", "B"] {
            let pack = info(&structure, &format!("Bundle/{inner}"));
            assert_eq!((pack.name.as_str(), &pack.package), (inner, &None));
        }
    }

    #[test]
    fn a_package_inside_a_license_pack_makes_a_nested_pack() {
        let file = "Kenney/Extra/datapackage.json";
        let paths = [
            "Kenney/License.txt",
            "Kenney/Preview.png",
            "Kenney/Extra/x.glb",
            file,
        ];
        let packages = [(file, meta(Some("Extra Kit"), None))];
        let (structure, asked) = derive_packaged(&paths, &Overrides::new(), &packages);
        assert_eq!(asked, [file]);
        assert_eq!(packs(&structure), ["Kenney", "Kenney/Extra"]);
        assert_eq!(info(&structure, "Kenney").package, None);
        assert_eq!(info(&structure, "Kenney/Extra").name, "Extra Kit");
        assert_eq!(structure.roles[3], Some(SupportRole::Doc));
    }

    #[test]
    fn not_a_pack_keeps_a_package_folder_plain_and_its_file_unread() {
        let paths = ["kit/datapackage.json", "kit/a.glb"];
        let (structure, asked) = derive_packaged(
            &paths,
            &marks(&[("kit", PackMark::NotPack)]),
            &[(paths[0], meta(Some("Kit"), None))],
        );
        assert_eq!(asked, [] as [&str; 0]);
        assert_eq!(packs(&structure), [] as [&str; 0]);
        // Outside any pack, the file is a visible document.
        assert_eq!(structure.roles, [None, None]);
        assert_eq!(structure.folders["kit"].item_count, 2);
    }

    #[test]
    fn package_packs_dont_count_toward_the_sibling_rule() {
        let with = |marker: &str| {
            let paths = [
                format!("P/A/{marker}"),
                "P/A/a.glb".to_string(),
                format!("P/B/{marker}"),
                "P/B/b.glb".to_string(),
                "P/C/c.glb".to_string(),
            ];
            let (structure, _) = derive_packaged(
                &paths.iter().map(String::as_str).collect::<Vec<_>>(),
                &Overrides::new(),
                &[],
            );
            packs(&structure)
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(with("datapackage.json"), ["P/A", "P/B"]);
        // Two license packs of three make the third one too.
        assert_eq!(with("License.txt"), ["P/A", "P/B", "P/C"]);
    }

    #[test]
    fn a_pack_without_a_datapackage_json_derives_as_before_and_reads_none() {
        let structure = super::derive(
            KENNEY.map(|p| (p, 1)),
            &Overrides::new(),
            &UnityMaterials::new(),
            |_| LicenseText::default(),
            |path| panic!("read {path}"),
            |_| None,
        );
        assert_eq!(structure, derive(KENNEY));
        assert!(structure
            .folders
            .values()
            .filter_map(|f| f.pack.as_ref())
            .all(|p| p.package.is_none()));
    }

    /// Collects what is logged on this thread while the guard lives.
    fn capture_logs() -> (
        tracing::subscriber::DefaultGuard,
        std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    ) {
        #[derive(Clone)]
        struct Buffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = Buffer(Default::default());
        let logs = buffer.0.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || buffer.clone())
            .with_ansi(false)
            .without_time()
            .with_max_level(tracing::Level::WARN)
            .finish();
        (tracing::subscriber::set_default(subscriber), logs)
    }

    /// The `datapackage.json` that `pool` holds for pack `path`.
    async fn stored_package(pool: &Pool<Sqlite>, path: &str) -> PackageFile {
        stored_pack(pool, path).await.package.expect("a package")
    }

    async fn set_mtime(pool: &Pool<Sqlite>, path: &str, mtime: i64) {
        sqlx::query("UPDATE assets SET modified_at = ? WHERE file_path = ?")
            .bind(mtime)
            .bind(path)
            .execute(pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_pass_reads_a_datapackage_json_once_and_again_only_once_it_changes() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("kit/datapackage.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"title": "City Pack", "image": "Art/cover.png"}"#).unwrap();
        let pool = memory_library_pool().await;
        let path = "kit/datapackage.json";
        for path in [path, "kit/Art/cover.png", "kit/Preview.png", "kit/a.glb"] {
            insert_path(&pool, path).await;
        }

        rebuild(&pool, root.path()).await.unwrap();
        let read = stored_pack(&pool, "kit").await;
        assert_eq!(read.name, "City Pack");
        assert_eq!(read.cover.as_deref(), Some("kit/Art/cover.png"));
        let package = read.package.unwrap();
        assert_eq!(
            (package.meta, package.parser, package.size_bytes),
            (
                meta(Some("City Pack"), Some("kit/Art/cover.png")),
                PACKAGE_PARSER,
                1
            )
        );
        let (role,): (Option<String>,) =
            sqlx::query_as("SELECT support_role FROM assets WHERE file_path = ?")
                .bind(path)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(role.as_deref(), Some("doc"));

        // A rerun reads nothing: a read of the missing root would fail and clear the record.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        std::fs::write(&file, r#"{"title": "Town Pack"}"#).unwrap();
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 0);
        assert_eq!(stored_pack(&pool, "kit").await.name, "City Pack");

        // A changed mtime reads the file again, once.
        set_mtime(&pool, path, 5).await;
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        let changed = stored_pack(&pool, "kit").await;
        assert_eq!(changed.name, "Town Pack");
        assert_eq!(changed.cover.as_deref(), Some("kit/Preview.png"));
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);

        // Changed again but missing on disk: the pack keeps what the file said and records no
        // read, so the next pass reads it once it can.
        set_mtime(&pool, path, 6).await;
        rebuild(&pool, unmounted()).await.unwrap();
        let dropped = stored_pack(&pool, "kit").await;
        assert_eq!(dropped.name, "Town Pack");
        let package = dropped.package.unwrap();
        assert_eq!(
            (package.parser, package.size_bytes, package.modified_at),
            (0, 0, 0)
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        std::fs::write(&file, r#"{"title": "Village Pack"}"#).unwrap();
        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        let back = stored_package(&pool, "kit").await;
        assert_eq!(
            (back.meta.title.as_deref(), back.modified_at),
            (Some("Village Pack"), 6)
        );
    }

    #[tokio::test]
    async fn a_bad_datapackage_json_is_ignored_once_and_read_again_once_it_changes() {
        let big = format!(
            "{{\"title\": \"Big\"{}}}",
            " ".repeat(PACKAGE_BYTES as usize)
        );
        let valid = r#"{"title": "Too Big"}"#;
        // The bytes on disk, the size indexed, and the reason logged
        for (bytes, size, reason) in [
            (b"{\"title\": ".as_slice(), 1, "invalid JSON"),
            (b"[]".as_slice(), 1, "not a JSON object"),
            (b"\"text\"".as_slice(), 1, "not a JSON object"),
            (b"{\"title\": \"\xff\"}".as_slice(), 1, "not UTF-8"),
            // Indexed at more than 1 MiB: never opened, so its valid title isn't seen
            (valid.as_bytes(), PACKAGE_BYTES as i64 + 1, "larger than"),
            // Grown past 1 MiB since it was indexed
            (big.as_bytes(), 1, "larger than"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let kit = root.path().join("kit");
            std::fs::create_dir_all(&kit).unwrap();
            std::fs::write(kit.join("datapackage.json"), bytes).unwrap();
            std::fs::write(kit.join("License.txt"), KENNEY_LICENSE).unwrap();
            let pool = memory_library_pool().await;
            let path = "kit/datapackage.json";
            for path in [path, "kit/License.txt", "kit/a.glb"] {
                insert_path(&pool, path).await;
            }
            sqlx::query("UPDATE assets SET size_bytes = ? WHERE file_path = ?")
                .bind(size)
                .bind(path)
                .execute(&pool)
                .await
                .unwrap();

            let (guard, logs) = capture_logs();
            rebuild(&pool, root.path()).await.unwrap();
            drop(guard);
            let logs = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
            let warning = format!("WARN structure: Ignoring {path}: {reason}");
            assert!(logs.contains(&warning), "{reason}: {logs}");
            // The pack falls back to its license file, and records the read with no fields.
            let pack = stored_pack(&pool, "kit").await;
            assert_eq!(pack.name, "Car Kit", "{reason}");
            assert_eq!(
                pack.package,
                Some(PackageFile {
                    path: path.to_string(),
                    meta: PackageMeta::default(),
                    license: None,
                    parser: PACKAGE_PARSER,
                    size_bytes: size,
                    modified_at: 0,
                }),
                "{reason}"
            );
            // Neither file is read again.
            assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0, "{reason}");

            // Fixed, with a new mtime, it is read again.
            std::fs::write(kit.join("datapackage.json"), r#"{"title": "Fixed"}"#).unwrap();
            sqlx::query("UPDATE assets SET size_bytes = 1, modified_at = 7 WHERE file_path = ?")
                .bind(path)
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1, "{reason}");
            assert_eq!(stored_pack(&pool, "kit").await.name, "Fixed", "{reason}");
        }
    }

    #[tokio::test]
    async fn a_datapackage_json_of_exactly_the_limit_is_read() {
        let head = r#"{"title": "Exact""#;
        let exact = format!(
            "{head}{}}}",
            " ".repeat(PACKAGE_BYTES as usize - head.len() - 1)
        );
        assert_eq!(exact.len() as u64, PACKAGE_BYTES);
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("kit")).unwrap();
        std::fs::write(root.path().join("kit/datapackage.json"), &exact).unwrap();
        let pool = memory_library_pool().await;
        let path = "kit/datapackage.json";
        for path in [path, "kit/a.glb"] {
            insert_path(&pool, path).await;
        }
        sqlx::query("UPDATE assets SET size_bytes = ? WHERE file_path = ?")
            .bind(PACKAGE_BYTES as i64)
            .bind(path)
            .execute(&pool)
            .await
            .unwrap();

        let (guard, logs) = capture_logs();
        rebuild(&pool, root.path()).await.unwrap();
        drop(guard);
        let logs = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
        assert!(!logs.contains("Ignoring"), "{logs}");
        let package = stored_package(&pool, "kit").await;
        assert_eq!(
            (package.meta.title.as_deref(), package.size_bytes),
            (Some("Exact"), PACKAGE_BYTES as i64)
        );
        assert_eq!(stored_pack(&pool, "kit").await.name, "Exact");
    }

    #[tokio::test]
    async fn a_datapackage_json_read_by_an_older_parser_is_read_again_once() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("kit")).unwrap();
        std::fs::write(
            root.path().join("kit/datapackage.json"),
            r#"{"title": "City Pack"}"#,
        )
        .unwrap();
        let pool = memory_library_pool().await;
        for path in ["kit/datapackage.json", "kit/a.glb"] {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, root.path()).await.unwrap();
        // A read with the file's own size and mtime, by a parser older than `PACKAGE_PARSER`
        sqlx::query(
            r#"UPDATE folders SET pack_json = json_set(pack_json, '$.package.title', 'Stale',
                   '$.name', 'Stale', '$.package.parser', 0)
               WHERE path = 'kit'"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let stale = stored_package(&pool, "kit").await;
        assert_eq!(
            (
                stale.meta.title.as_deref(),
                stale.parser,
                stale.size_bytes,
                stale.modified_at
            ),
            (Some("Stale"), 0, 1, 0)
        );

        assert_eq!(rebuild(&pool, root.path()).await.unwrap(), 1);
        let package = stored_package(&pool, "kit").await;
        assert_eq!(
            (package.meta.title.as_deref(), package.parser),
            (Some("City Pack"), PACKAGE_PARSER)
        );
        assert_eq!(stored_pack(&pool, "kit").await.name, "City Pack");
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_pack_without_a_datapackage_json_keeps_its_pack_json_byte_for_byte() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("kit")).unwrap();
        std::fs::write(root.path().join("kit/License.txt"), KENNEY_LICENSE).unwrap();
        let pool = memory_library_pool().await;
        for path in ["kit/License.txt", "kit/Preview.png", "kit/a.glb"] {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, root.path()).await.unwrap();
        let (json,): (String,) = sqlx::query_as("SELECT pack_json FROM folders WHERE path = 'kit'")
            .fetch_one(&pool)
            .await
            .unwrap();
        // As passes before `PackInfo::package` wrote it
        let before = r#"{"name":"Car Kit","cover":"kit/Preview.png","gallery":["kit/Preview.png"],"license":{"path":"kit/License.txt","kind":"CC0","header":{"name":"Car Kit","version":"3.1","author":"Kenney"},"parser":1,"sizeBytes":1,"modifiedAt":0},"kinds":{"3d_model":1,"document":1,"texture":1},"sizeBytes":3}"#;
        assert_eq!(json, before);
        assert_eq!(parse_pack(Some(before)).unwrap().package, None);
        // Nothing is read or written again.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_count_change_keeps_the_pack_info_and_writes_only_the_counts() {
        let pool = memory_library_pool().await;
        for path in KENNEY {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        let crate_glb = "3D assets/Platformer Kit/Models/crate.glb";
        insert_path(&pool, crate_glb).await;
        // The kit, `Models`, `3D assets` and the root
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 4);
        let paths = [&KENNEY[..], &[crate_glb]].concat();
        assert_eq!(
            stored_pack(&pool, "3D assets/Platformer Kit").await,
            info(&derive(paths), "3D assets/Platformer Kit").clone()
        );
    }

    /// A library over an in-memory pool whose root is a temp folder, so it has a lock file.
    async fn locked_library() -> (tempfile::TempDir, Database, LibraryHandle) {
        let dir = tempfile::Builder::new()
            .prefix("opendam-lib-")
            .tempdir()
            .unwrap();
        std::fs::create_dir_all(dir.path().join(".opendam")).unwrap();
        let library = LibraryHandle {
            root_path: dir.path().to_path_buf(),
            ..crate::db::memory_library("lib", memory_library_pool().await)
        };
        let db = crate::db::memory_database(vec![library.clone()]).await;
        (dir, db, library)
    }

    #[tokio::test]
    async fn a_commands_pass_waits_5_s_for_another_holder_then_runs_late_never_lost() {
        let (dir, db, library) = locked_library().await;
        let pool = &library.pool;
        let lock_file = dir.path().join(".opendam/index.lock");
        insert_path(pool, "kits/kit/model.glb").await;
        insert_path(pool, "kits/other/rock.glb").await;
        rebuild(pool, &library.root_path).await.unwrap();
        let mut late = db.late_passes.subscribe();

        // Another machine's fresh lock, and a command that changed the indexed paths.
        std::fs::write(&lock_file, "another machine").unwrap();
        sqlx::query("DELETE FROM assets WHERE file_path = 'kits/other/rock.glb'")
            .execute(pool)
            .await
            .unwrap();
        let started = Instant::now();
        rebuild_library(&db, &library).await;

        let waited = started.elapsed();
        assert!(waited >= COMMAND_WAIT, "it waited only {waited:?}");
        assert!(waited < COMMAND_WAIT * 2, "it waited {waited:?}");
        assert_eq!(
            derived_rows(pool).await.folders,
            fresh_pass(&["kits/kit/model.glb", "kits/other/rock.glb"])
                .await
                .folders,
            "the pass ran while another holder had the lock"
        );
        assert!(is_pending(pool).await);
        assert_eq!(
            std::fs::read_to_string(&lock_file).unwrap(),
            "another machine",
            "the other machine's lock is left alone"
        );

        // A second command times out too, and leaves its pass to the follow-up already waiting.
        rebuild_library(&db, &library).await;
        assert_eq!(db.follow_ups.lock().unwrap().len(), 1);

        // The other machine lets go: the one follow-up task runs the pass and says so, once.
        std::fs::remove_file(&lock_file).unwrap();
        let ran = tokio::time::timeout(Duration::from_secs(10), late.recv()).await;
        assert_eq!(ran.expect("no follow-up pass ran").unwrap(), "lib");
        assert_eq!(
            derived_rows(pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
        assert!(!is_pending(pool).await);
        assert!(!lock_file.exists(), "the follow-up task kept the lock");
        let again = tokio::time::timeout(FOLLOW_UP_RETRY * 2, late.recv()).await;
        assert!(again.is_err(), "a second follow-up ran: {again:?}");
        assert!(db.follow_ups.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_pass_leaves_its_pass_pending_but_not_for_its_own_release() {
        let (dir, _db, library) = locked_library().await;
        let pool = &library.pool;
        insert_path(pool, "kits/kit/model.glb").await;
        sqlx::query(
            "CREATE TRIGGER the_share_went_away BEFORE INSERT ON folders BEGIN
                 SELECT RAISE(ABORT, 'disk I/O error');
             END",
        )
        .execute(pool)
        .await
        .unwrap();
        let lock = IndexLock::try_acquire(dir.path()).await.unwrap();

        assert!(rebuild(pool, dir.path()).await.is_err());
        assert!(is_pending(pool).await, "a failed pass cleared the flag");

        // The share is back, but the holder whose pass just failed doesn't retry it at release.
        sqlx::query("DROP TRIGGER the_share_went_away")
            .execute(pool)
            .await
            .unwrap();
        lock.release(pool, dir.path()).await;
        assert!(
            derived_rows(pool).await.folders.is_empty(),
            "the release retried its own failed pass"
        );
        assert!(is_pending(pool).await);

        // The next entry point runs it.
        rebuild(pool, dir.path()).await.unwrap();
        assert!(!is_pending(pool).await);
        assert_eq!(
            derived_rows(pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
    }

    #[tokio::test]
    async fn a_commands_pass_takes_a_stale_lock_and_lets_go_of_it() {
        let (dir, db, library) = locked_library().await;
        let lock_file = dir.path().join(".opendam/index.lock");
        // A dead holder's lock, stale for an hour.
        std::fs::write(&lock_file, "a dead holder").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&lock_file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        insert_path(&library.pool, "kits/kit/model.glb").await;

        rebuild_library(&db, &library).await;

        assert_eq!(
            derived_rows(&library.pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
        assert!(!lock_file.exists());
    }

    #[tokio::test]
    async fn a_holder_runs_a_pending_pass_before_it_releases_unless_it_lost_the_lock() {
        let (dir, _db, library) = locked_library().await;
        let pool = &library.pool;
        let lock_file = dir.path().join(".opendam/index.lock");
        insert_path(pool, "kits/kit/model.glb").await;

        let lost = IndexLock::try_acquire(dir.path()).await.unwrap();
        mark_pending(pool).await;
        std::fs::write(&lock_file, "another machine").unwrap();
        lost.release(pool, dir.path()).await;
        assert!(
            derived_rows(pool).await.folders.is_empty(),
            "a holder that lost its lock ran a pass"
        );
        assert!(is_pending(pool).await);

        std::fs::remove_file(&lock_file).unwrap();
        let held = IndexLock::try_acquire(dir.path()).await.unwrap();
        held.release(pool, dir.path()).await;
        assert_eq!(
            derived_rows(pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
        assert!(!is_pending(pool).await, "the pass didn't clear the flag");
        assert!(!lock_file.exists());

        // With nothing pending, a release runs no pass.
        insert_path(pool, "kits/other/rock.glb").await;
        IndexLock::try_acquire(dir.path())
            .await
            .unwrap()
            .release(pool, dir.path())
            .await;
        assert_eq!(
            derived_rows(pool).await.folders,
            fresh_pass(&["kits/kit/model.glb"]).await.folders
        );
    }

    #[tokio::test]
    async fn a_flag_set_during_a_pass_outlives_it_for_the_release() {
        let (dir, _db, library) = locked_library().await;
        let pool = &library.pool;
        insert_path(pool, "kits/kit/model.glb").await;
        mark_pending(pool).await;
        // Another machine's command leaves a pass pending while this one writes its folders.
        sqlx::query(
            "CREATE TRIGGER pending_during_the_pass AFTER INSERT ON folders BEGIN
                 INSERT OR REPLACE INTO library_meta (key, value) VALUES ('structure_pending', '1');
             END",
        )
        .execute(pool)
        .await
        .unwrap();

        rebuild(pool, dir.path()).await.unwrap();
        assert!(
            is_pending(pool).await,
            "the pass cleared a flag set while it ran"
        );

        sqlx::query("DROP TRIGGER pending_during_the_pass")
            .execute(pool)
            .await
            .unwrap();
        IndexLock::try_acquire(dir.path())
            .await
            .unwrap()
            .release(pool, dir.path())
            .await;
        assert!(!is_pending(pool).await, "the release left the pass pending");
    }

    #[tokio::test]
    async fn a_commands_pass_takes_the_lock_once_its_holder_lets_go_within_the_wait() {
        let (dir, db, library) = locked_library().await;
        let lock_file = dir.path().join(".opendam/index.lock");
        insert_path(&library.pool, "kits/kit/model.glb").await;
        std::fs::write(&lock_file, "another machine").unwrap();
        tokio::spawn({
            let lock_file = lock_file.clone();
            async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                std::fs::remove_file(lock_file).unwrap();
            }
        });

        let started = Instant::now();
        rebuild_library(&db, &library).await;

        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_secs(1),
            "it waited only {waited:?}"
        );
        assert!(waited < COMMAND_WAIT, "it waited {waited:?}");
        assert_eq!(
            derived_rows(&library.pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
        assert!(!is_pending(&library.pool).await);
        assert!(!lock_file.exists());
    }

    #[tokio::test]
    async fn a_follow_up_task_leaves_an_offline_librarys_pass_pending() {
        let (dir, db, library) = locked_library().await;
        insert_path(&library.pool, "kits/kit/model.glb").await;
        std::fs::write(dir.path().join(".opendam/index.lock"), "another machine").unwrap();
        let mut late = db.late_passes.subscribe();
        rebuild_library(&db, &library).await;
        assert!(is_pending(&library.pool).await);

        // The share goes away before the follow-up task's first try.
        std::fs::remove_dir_all(dir.path()).unwrap();
        let ran = tokio::time::timeout(FOLLOW_UP_RETRY * 2, late.recv()).await;

        assert!(ran.is_err(), "the follow-up task ran a pass: {ran:?}");
        assert!(derived_rows(&library.pool).await.folders.is_empty());
        assert!(
            is_pending(&library.pool).await,
            "the next open or index run has no pass left to run"
        );
    }

    #[tokio::test]
    async fn a_commands_pass_waits_for_the_index_run_holding_the_lock() {
        let pool = memory_library_pool().await;
        let library = crate::db::memory_library("lib", pool.clone());
        let db = std::sync::Arc::new(crate::db::memory_database(vec![library.clone()]).await);
        let lock = db.index_lock("lib");
        let run = lock.lock().await;

        let pass = tokio::spawn({
            let db = db.clone();
            async move { rebuild_library(&db, &library).await }
        });
        insert_path(&pool, "kits/kit/model.glb").await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !pass.is_finished(),
            "the pass ran while an index run held the lock"
        );
        assert!(derived_rows(&pool).await.folders.is_empty());

        drop(run);
        pass.await.unwrap();
        assert_eq!(
            derived_rows(&pool).await,
            fresh_pass(&["kits/kit/model.glb"]).await
        );
    }

    #[tokio::test]
    async fn a_pass_of_more_than_one_batch_writes_every_row() {
        let pool = memory_library_pool().await;
        let paths: Vec<String> = (0..450)
            .flat_map(|i| {
                [
                    format!("kits/kit {i}/model.glb"),
                    format!("kits/kit {i}/License.txt"),
                ]
            })
            .collect();
        for path in &paths {
            insert_path(&pool, path).await;
        }
        // The root, `kits`, 450 kits and 450 licenses
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 902);
        sqlx::query("DELETE FROM assets WHERE file_path LIKE 'kits/kit 1%'")
            .execute(&pool)
            .await
            .unwrap();
        let rest: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| !p.starts_with("kits/kit 1"))
            .collect();
        // 111 kits go (1, 10-19, 100-199), and the root and `kits` change their count.
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 113);
        assert_eq!(derived_rows(&pool).await, fresh_pass(&rest).await);
    }

    /// The Car Kit's sedan in its three formats, by path. The GLB is the main item.
    pub(crate) const SEDAN: [&str; 3] = [
        "3D assets/Car Kit/Models/FBX format/sedan.fbx",
        "3D assets/Car Kit/Models/GLB format/sedan.glb",
        "3D assets/Car Kit/Models/OBJ format/sedan.obj",
    ];
    /// Kenney's render of the sedan, which is no member of its group.
    pub(crate) const SEDAN_RENDER: &str = "3D assets/Car Kit/Previews/sedan.png";

    /// A library holding `KENNEY_3D_KIT` after its first pass, each asset's id its path.
    pub(crate) async fn car_kit() -> Pool<Sqlite> {
        let pool = memory_library_pool().await;
        for path in KENNEY_3D_KIT {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        pool
    }

    /// Every file holding a row of `sql` (`SELECT asset_id, <value> FROM ...`), by path, with
    /// that row's value.
    pub(crate) async fn rows(pool: &Pool<Sqlite>, sql: &str) -> Vec<(String, String)> {
        sqlx::query_as(&format!("SELECT * FROM ({sql}) ORDER BY 1, 2"))
            .fetch_all(pool)
            .await
            .unwrap()
    }

    /// `(id, value)` for each of `ids`, in order.
    pub(crate) fn each(ids: &[&str], value: &str) -> Vec<(String, String)> {
        ids.iter()
            .map(|id| (id.to_string(), value.to_string()))
            .collect()
    }

    async fn run(pool: &Pool<Sqlite>, sql: &str) {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    #[tokio::test]
    async fn group_members_are_a_files_whole_group_or_the_file_alone() {
        let pool = car_kit().await;
        for id in SEDAN {
            let mut members = group_members(&pool, id).await.unwrap();
            members.sort();
            assert_eq!(members, SEDAN, "{id}");
        }
        for id in [SEDAN_RENDER, "3D assets/Car Kit/Preview.png", "not indexed"] {
            assert_eq!(group_members(&pool, id).await.unwrap(), [id]);
        }
    }

    /// The metadata columns of every model of the sedan and of its render.
    async fn sedan_fields(pool: &Pool<Sqlite>) -> Vec<(String, String)> {
        rows(
            pool,
            "SELECT id, rating || ' ' || color_label || ' ' || is_favorite || ' ' || description
             FROM assets WHERE file_path LIKE '%/sedan.%'",
        )
        .await
    }

    #[tokio::test]
    async fn a_group_that_forms_gives_every_member_the_union_of_its_files_metadata() {
        let pool = memory_library_pool().await;
        for path in [SEDAN[0], SEDAN_RENDER] {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        // The FBX on its own is tagged, collected, rated and described, and so is the render.
        for sql in [
            "INSERT INTO asset_tags (asset_id, tag_id) VALUES
                 ('3D assets/Car Kit/Models/FBX format/sedan.fbx', 'car'),
                 ('3D assets/Car Kit/Previews/sedan.png', 'render')",
            "INSERT INTO collection_assets (collection_id, asset_id) VALUES
                 ('vehicles', '3D assets/Car Kit/Models/FBX format/sedan.fbx'),
                 ('pictures', '3D assets/Car Kit/Previews/sedan.png')",
            "UPDATE assets SET rating = 4, color_label = 'blue', description = 'four doors'",
        ] {
            run(&pool, sql).await;
        }
        // The GLB and OBJ arrive, the GLB with a tag and a color label of its own.
        for path in [SEDAN[1], SEDAN[2]] {
            insert_path(&pool, path).await;
        }
        run(
            &pool,
            "INSERT INTO asset_tags (asset_id, tag_id) VALUES
                 ('3D assets/Car Kit/Models/GLB format/sedan.glb', 'low-poly');
             UPDATE assets SET color_label = 'red' WHERE extension = 'glb'",
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();

        let mut tags = [each(&SEDAN, "car"), each(&SEDAN, "low-poly")].concat();
        tags.push((SEDAN_RENDER.into(), "render".into()));
        tags.sort();
        assert_eq!(
            rows(&pool, "SELECT asset_id, tag_id FROM asset_tags").await,
            tags
        );
        let mut collections = each(&SEDAN, "vehicles");
        collections.push((SEDAN_RENDER.into(), "pictures".into()));
        assert_eq!(
            rows(
                &pool,
                "SELECT asset_id, collection_id FROM collection_assets"
            )
            .await,
            collections
        );
        // The GLB's color label wins. It has no rating or description, so the FBX's fill in.
        let mut fields = each(&SEDAN, "4 red 0 four doors");
        fields.push((SEDAN_RENDER.into(), "4 blue 0 four doors".into()));
        assert_eq!(sedan_fields(&pool).await, fields);
    }

    #[tokio::test]
    async fn a_file_that_joins_a_group_gets_its_tags_and_its_main_items_fields() {
        let pool = memory_library_pool().await;
        for path in [SEDAN[0], SEDAN[1]] {
            insert_path(&pool, path).await;
        }
        rebuild(&pool, unmounted()).await.unwrap();
        run(
            &pool,
            "INSERT INTO asset_tags (asset_id, tag_id) VALUES
                 ('3D assets/Car Kit/Models/FBX format/sedan.fbx', 'car'),
                 ('3D assets/Car Kit/Models/GLB format/sedan.glb', 'car');
             UPDATE assets SET rating = 2, is_favorite = 1, description = 'sedan'
                 WHERE extension = 'glb';
             UPDATE assets SET rating = 5, color_label = 'green', description = 'old'
                 WHERE extension = 'fbx'",
        )
        .await;
        insert_path(&pool, SEDAN[2]).await;
        run(
            &pool,
            "INSERT INTO asset_tags (asset_id, tag_id) VALUES
                 ('3D assets/Car Kit/Models/OBJ format/sedan.obj', 'wavefront');
             UPDATE assets SET rating = 1 WHERE extension = 'obj'",
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();

        assert_eq!(
            rows(&pool, "SELECT asset_id, tag_id FROM asset_tags").await,
            {
                let mut tags = [each(&SEDAN, "car"), each(&SEDAN, "wavefront")].concat();
                tags.sort();
                tags
            }
        );
        // The GLB's rating, favorite and description; the FBX's color label, the GLB having none.
        assert_eq!(sedan_fields(&pool).await, each(&SEDAN, "2 green 1 sedan"));
    }

    #[tokio::test]
    async fn levels_that_were_apart_share_their_metadata_once_they_group() {
        let paths = ["Kit/Rock_LOD0.glb", "Kit/Rock_LOD1.glb"];
        let pool = memory_library_pool().await;
        for path in paths {
            insert_path(&pool, path).await;
        }
        run(
            &pool,
            "INSERT INTO asset_tags (asset_id, tag_id) VALUES ('Kit/Rock_LOD1.glb', 'stone');
             UPDATE assets SET rating = 3 WHERE file_name = 'Rock_LOD0.glb';
             UPDATE assets SET rating = 5 WHERE file_name = 'Rock_LOD1.glb'",
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();

        assert_eq!(
            rows(&pool, "SELECT asset_id, tag_id FROM asset_tags").await,
            each(&paths, "stone")
        );
        assert_eq!(
            rows(&pool, "SELECT file_name, CAST(rating AS TEXT) FROM assets").await,
            [
                ("Rock_LOD0.glb".into(), "3".into()),
                ("Rock_LOD1.glb".into(), "3".into())
            ]
        );
    }

    #[tokio::test]
    async fn a_group_that_forms_gives_every_member_its_main_items_export_edits() {
        let pool = memory_library_pool().await;
        for path in SEDAN {
            insert_path(&pool, path).await;
        }
        // Edited while each was on its own, as the group's folders were named otherwise
        run(
            &pool,
            r#"INSERT INTO export_edits (asset_id, edits) VALUES
                 ('3D assets/Car Kit/Models/FBX format/sedan.fbx', '{"assetName":"Old","rig":"generic"}'),
                 ('3D assets/Car Kit/Models/GLB format/sedan.glb', '{"assetName":"Sedan"}'),
                 ('3D assets/Car Kit/Models/OBJ format/sedan.obj', '{"rig":"none","facingQuarterTurns":1}')"#,
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();

        // The GLB is the main item: its name wins, and the FBX, first by path, fills the rest
        let edits = r#"{"assetName":"Sedan","facingQuarterTurns":1,"rig":"generic"}"#;
        assert_eq!(
            rows(&pool, "SELECT asset_id, edits FROM export_edits").await,
            each(&SEDAN, edits)
        );
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_dissolved_groups_files_keep_what_they_have() {
        let pool = car_kit().await;
        run(
            &pool,
            "INSERT INTO asset_tags (asset_id, tag_id) SELECT id, 'car' FROM assets
                 WHERE file_path LIKE '%/sedan.%' AND extension != 'png';
             UPDATE assets SET rating = 3;
             DELETE FROM assets WHERE file_path LIKE '%/sedan.glb' OR file_path LIKE '%/sedan.obj'",
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();

        // The FBX is on its own now, with the tag and the rating it had.
        assert_eq!(
            rows(
                &pool,
                "SELECT asset_id, tag_id FROM asset_tags WHERE asset_id IN (SELECT id FROM assets)"
            )
            .await,
            each(&SEDAN[..1], "car")
        );
        assert_eq!(
            sedan_fields(&pool).await,
            [
                (SEDAN[0].to_string(), "3 none 0 ".to_string()),
                (SEDAN_RENDER.to_string(), "3 none 0 ".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn groups_formed_before_group_writes_union_once() {
        let pool = car_kit().await;
        run(
            &pool,
            "DELETE FROM library_meta;
             INSERT INTO asset_tags (asset_id, tag_id) VALUES
                 ('3D assets/Car Kit/Models/FBX format/sedan.fbx', 'car')",
        )
        .await;

        rebuild(&pool, unmounted()).await.unwrap();
        assert_eq!(
            rows(&pool, "SELECT asset_id, tag_id FROM asset_tags").await,
            each(&SEDAN, "car")
        );

        // Once recorded, a pass with no change to the group leaves the tags alone.
        run(&pool, "DELETE FROM asset_tags WHERE asset_id LIKE '%.obj'").await;
        assert_eq!(rebuild(&pool, unmounted()).await.unwrap(), 0);
        assert_eq!(
            rows(&pool, "SELECT asset_id, tag_id FROM asset_tags").await,
            each(&SEDAN[..2], "car")
        );
    }

    /// Statements that write one asset's metadata.
    const METADATA_WRITES: [&str; 10] = [
        "UPDATE assets SET rating",
        "UPDATE assets SET color_label",
        "UPDATE assets SET is_favorite",
        "UPDATE assets SET description",
        "INTO asset_tags",
        "INTO collection_assets",
        "DELETE FROM asset_tags WHERE asset_id = ? AND",
        "DELETE FROM collection_assets WHERE collection_id = ? AND asset_id",
        "INTO export_edits",
        "DELETE FROM export_edits",
    ];

    /// Every function outside tests that holds one of `METADATA_WRITES`, by file, and whether it
    /// expands its assets: through `group_members`, or `folder_members` for a folder's files.
    fn metadata_writers() -> Vec<(String, String, bool)> {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        files.sort();
        let mut writers = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let code = text.split("mod tests {").next().unwrap();
            // Each top-level item, from one unindented line to the next.
            let mut items: Vec<String> = Vec::new();
            for line in code.lines() {
                if items.is_empty() || !(line.is_empty() || line.starts_with([' ', '}', ')'])) {
                    items.push(String::new());
                }
                let item = items.last_mut().unwrap();
                item.push_str(line);
                item.push('\n');
            }
            for item in items {
                if !METADATA_WRITES.iter().any(|w| item.contains(w)) {
                    continue;
                }
                let name = item
                    .split_once("fn ")
                    .map(|(_, rest)| rest.split(['(', '<']).next().unwrap().to_string())
                    .unwrap_or_default();
                let file = file.strip_prefix(&root).unwrap().display().to_string();
                let expands = item.contains("group_members(") || item.contains("folder_members(");
                writers.push((file, name, expands));
            }
        }
        writers
    }

    #[test]
    fn no_metadata_write_bypasses_group_members() {
        let writers = metadata_writers();
        let names: Vec<(&str, &str, bool)> = writers
            .iter()
            .map(|(file, name, expands)| (file.as_str(), name.as_str(), *expands))
            .collect();
        assert_eq!(
            names,
            [
                ("autotag/store.rs", "write_batch", true),
                ("autotag/undo.rs", "remove_pairs", true),
                ("commands/asset.rs", "apply_asset_patch", true),
                ("commands/asset.rs", "toggle_favorite_in", true),
                ("commands/asset.rs", "update_assets_in", true),
                ("commands/asset.rs", "set_assets_tag_in", true),
                ("commands/collection.rs", "add_assets_to_collection", true),
                (
                    "commands/collection.rs",
                    "remove_assets_from_collection",
                    true
                ),
                ("commands/folder.rs", "tag_folder_in", true),
                ("commands/folder.rs", "collect_folder_in", true),
                ("export/edits.rs", "write", true),
                // The union itself, which writes to a group's members by their ids.
                ("structure.rs", "apply_unions", false),
            ],
            "a metadata write must expand its asset through `group_members` (plan C20)"
        );
    }
}
