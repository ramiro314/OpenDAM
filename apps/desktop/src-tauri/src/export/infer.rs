//! Materials and texture sets (plan game-export C7, C8). A pack's images are grouped into
//! texture sets, and each slot of a model's kept meshes is given a name, a surface and a texture
//! set per role, every role from the first source with an answer for the slot (D11):
//!
//! 1. the FBX's own texture references, resolved inside the pack;
//! 2. in a Unity pack, the slot's `.mat`, found through the model's `.fbx.meta` remap or by its
//!    name, and its textures through the pack's `.meta` GUIDs;
//! 3. images in the pack whose stem, without prefix and suffixes, is the slot's or the model's;
//! 4. images beside the model with its stem, as BaseColor.
//!
//! Your edits (C4) then replace what was inferred: a source image's layout, role and normal-map
//! convention, and a slot's name, surface and texture per role.
//!
//! Nothing here is stored: inferred values are recomputed at every check (D32).

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::export::fbx_facts::FbxFacts;
use crate::export::fingerprint::{Probes, Stamp};
use crate::export::names::{added_material, pascal};
use crate::export::textures::{read_stem, Convention, Layout, Role, SourceEdits, StemInfo};
use crate::export::unity;

/// An indexed image of a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    /// Relative to the library root, `/`-separated
    pub path: String,
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn stem_of(path: &str) -> &str {
    let name = file_name(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn extension_of(path: &str) -> &str {
    file_name(path).rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// How a stem is compared with another (C7 step 3, C8): as its default name, lowercased, so one
/// type prefix, case and word separators don't count. `""` matches nothing.
pub fn match_key(stem: &str) -> String {
    pascal(stem).to_ascii_lowercase()
}

/// The texture set an image whose stem reads as `stem` shares with the other images of its
/// folder (C8): its `match_key`, when a suffix names its role or layout and the key isn't empty.
/// `None` makes it a set of its own.
pub fn set_key(stem: &StemInfo) -> Option<String> {
    let key = match_key(&stem.base);
    (stem.layout.is_some() && !key.is_empty()).then_some(key)
}

/// How many folders apart `a` and `b` are: steps up from `a` to the folder they share, then down
/// to `b`.
fn folder_distance(a: &str, b: &str) -> usize {
    let a: Vec<&str> = a.split('/').filter(|p| !p.is_empty()).collect();
    let b: Vec<&str> = b.split('/').filter(|p| !p.is_empty()).collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    a.len() + b.len() - 2 * common
}

/// The order folders win in when several match a role (C7): `from`'s own folder first, then the
/// nearest, then by path ignoring case.
fn folder_rank(from: &str, dir: &str) -> (usize, String) {
    (folder_distance(from, dir), dir.to_lowercase())
}

/// Values read from files, kept for the session while each file keeps its size and mtime, as
/// `fbx_facts::Cached` keeps an FBX's facts, so a repeated Check reads none of them again. Each
/// file is stamped by the Check's `Probes` before it is looked up, so the fingerprint holds it.
struct FileMemo<T> {
    entries: Mutex<HashMap<PathBuf, (Stamp, T)>>,
}

impl<T: Clone> FileMemo<T> {
    fn new() -> Self {
        FileMemo {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// `read`'s value for the file at `path`, stamped `stamp` before the read (so a file changed
    /// during it is read again next time), read again only when its stamp changed. `None` when
    /// it is no file, which is kept for nothing.
    fn get(&self, path: &Path, stamp: Stamp, read: impl FnOnce(&Path) -> T) -> Option<T> {
        if !stamp.is_file() {
            return None;
        }
        let entries = &self.entries;
        if let Some((at, value)) = entries.lock().expect("file memo").get(path) {
            if *at == stamp {
                return Some(value.clone());
            }
        }
        let value = read(path);
        entries
            .lock()
            .expect("file memo")
            .insert(path.to_path_buf(), (stamp, value.clone()));
        Some(value)
    }
}

/// What inference has read from files, for a session: each image's cut alpha, each `.meta`'s
/// GUID and each `.mat`, kept while the file keeps its size and mtime. Its owner (`AppState`,
/// beside the FBX facts cache) passes it to every Check, so a repeated Check reads none of them
/// again.
pub struct Memo {
    /// Whether an image has a pixel with alpha below 0.5, by absolute path
    cut_alpha: FileMemo<bool>,
    /// The GUID a `.meta` file gives, by the `.meta`'s absolute path
    meta_guids: FileMemo<Option<String>>,
    /// A `.mat` file as read, by absolute path
    materials: FileMemo<Option<unity::Material>>,
}

impl Default for Memo {
    fn default() -> Self {
        Memo {
            cut_alpha: FileMemo::new(),
            meta_guids: FileMemo::new(),
            materials: FileMemo::new(),
        }
    }
}

/// Whether the image at `path` has a pixel with alpha below 0.5. Its header is read first, so
/// an image with no alpha channel (a JPG, an RGB PNG) is never decoded, and one with alpha is
/// decoded without a converted copy for the usual layouts. An image that can't be decoded has
/// none.
fn read_cut_alpha(path: &Path) -> bool {
    use image::{DynamicImage, DynamicImage::*, ImageDecoder, ImageReader};
    let decoder = ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(image::ImageError::IoError)
        .and_then(|reader| reader.into_decoder());
    let Ok(decoder) = decoder else {
        return false;
    };
    if !decoder.color_type().has_alpha() {
        return false;
    }
    match DynamicImage::from_decoder(decoder) {
        Ok(ImageRgba8(img)) => img.pixels().any(|p| p.0[3] < 128),
        Ok(ImageLumaA8(img)) => img.pixels().any(|p| p.0[1] < 128),
        Ok(ImageRgba16(img)) => img.pixels().any(|p| p.0[3] < 32768),
        Ok(ImageLumaA16(img)) => img.pixels().any(|p| p.0[1] < 32768),
        Ok(ImageRgba32F(img)) => img.pixels().any(|p| p.0[3] < 0.5),
        Ok(img) => img.to_rgba8().pixels().any(|p| p.0[3] < 128),
        Err(_) => false,
    }
}

/// A layout someone said an image has: a Unity material's property (`strong`, which wins over
/// the image's own suffix) or an FBX reference's type (which only fills in for a missing suffix).
#[derive(Debug, Clone, Copy)]
struct Hint {
    layout: Layout,
    strong: bool,
    /// The reference type's or property's place in `REFERENCE_TYPES` or `UNITY_PROPERTIES`
    rank: usize,
}

/// One texture set (C8): the images of one folder whose stems match once prefix and suffixes
/// are dropped.
#[derive(Debug, Clone)]
pub struct TextureSet {
    /// Indices into `PackImages::images`, by path
    pub sources: Vec<usize>,
}

/// A pack's images in their texture sets, with what the inference has learnt about them.
#[derive(Debug)]
pub struct PackImages {
    /// By path
    pub images: Vec<Image>,
    pub stems: Vec<StemInfo>,
    /// Each image's `match_key` of its stem without prefix and suffixes
    keys: Vec<String>,
    pub sets: Vec<TextureSet>,
    /// Each image's set
    pub set_of: Vec<usize>,
    hints: HashMap<usize, Hint>,
    /// Your edits to each image that has any (C4)
    edits: HashMap<usize, SourceEdits>,
}

impl PackImages {
    /// Groups `images` into texture sets: one per folder and stem key, and one of its own for each
    /// image whose suffix names no role or layout (it is a BaseColor).
    pub fn new(mut images: Vec<Image>) -> Self {
        images.sort_by(|a, b| a.path.cmp(&b.path));
        let stems: Vec<StemInfo> = images.iter().map(|i| read_stem(stem_of(&i.path))).collect();
        let mut sets: Vec<TextureSet> = Vec::new();
        let mut by_key: HashMap<(&str, String), usize> = HashMap::new();
        let mut set_of = Vec::with_capacity(images.len());
        let keys: Vec<String> = stems.iter().map(|s| match_key(&s.base)).collect();
        for (i, (image, stem)) in images.iter().zip(&stems).enumerate() {
            let key = set_key(stem);
            let shared = key
                .as_ref()
                .and_then(|key| by_key.get(&(dir_of(&image.path), key.clone())).copied());
            let set = shared.unwrap_or_else(|| {
                sets.push(TextureSet {
                    sources: Vec::new(),
                });
                if let Some(key) = key {
                    by_key.insert((dir_of(&image.path), key), sets.len() - 1);
                }
                sets.len() - 1
            });
            sets[set].sources.push(i);
            set_of.push(set);
        }
        PackImages {
            images,
            stems,
            keys,
            sets,
            set_of,
            hints: HashMap::new(),
            edits: HashMap::new(),
        }
    }

    /// Takes your edits to each image, by its asset id (C4), so they replace what is inferred.
    pub fn with_edits(mut self, edits: &HashMap<String, SourceEdits>) -> Self {
        self.edits = (self.images.iter().enumerate())
            .filter_map(|(i, image)| Some((i, *edits.get(&image.id)?)))
            .collect();
        self
    }

    /// Your edits to `image`.
    pub fn edits(&self, image: usize) -> SourceEdits {
        self.edits.get(&image).copied().unwrap_or_default()
    }

    /// The image at `path`, matched exactly.
    pub fn find(&self, path: &str) -> Option<usize> {
        self.images
            .binary_search_by(|i| i.path.as_str().cmp(path))
            .ok()
    }

    /// The image at `path`, each component matched ignoring case as `textures.py` does, the
    /// exact path first.
    fn find_ignoring_case(&self, path: &str) -> Option<usize> {
        self.find(path).or_else(|| {
            let lower = path.to_lowercase();
            self.images
                .iter()
                .position(|i| i.path.to_lowercase() == lower)
        })
    }

    /// An image's layout: yours (C4), else the inferred one.
    pub fn layout(&self, image: usize) -> Layout {
        self.edits(image).layout(self.inferred_layout(image))
    }

    /// An image's inferred layout: a Unity material's word for it, else its suffix's, else an
    /// FBX reference's, else BaseColor (C3).
    pub fn inferred_layout(&self, image: usize) -> Layout {
        let hint = self.hints.get(&image);
        hint.filter(|h| h.strong)
            .map(|h| h.layout)
            .or(self.stems[image].layout)
            .or(hint.map(|h| h.layout))
            .unwrap_or(Layout::Role(Role::BaseColor))
    }

    /// An image's normal-map convention: yours, else its `_DX`/`_GL` suffix's, else the pack's
    /// (D14).
    pub fn convention(&self, image: usize, pack: Convention) -> Convention {
        let inferred = self.inferred_convention(image, pack);
        self.edits(image).convention.unwrap_or(inferred)
    }

    /// An image's inferred normal-map convention: its suffix's, else the pack's.
    pub fn inferred_convention(&self, image: usize, pack: Convention) -> Convention {
        self.stems[image].convention.unwrap_or(pack)
    }

    /// Records `hint` for `image`, keeping the strongest of its hints: a Unity property's over
    /// an FBX reference's, then the first type or property in its list. So the layout an image
    /// ends up with doesn't depend on the order its hints come in.
    fn hint(&mut self, image: usize, hint: Hint) {
        let key = |h: &Hint| (!h.strong, h.rank);
        let better = self.hints.get(&image).is_none_or(|h| key(&hint) < key(h));
        if better {
            self.hints.insert(image, hint);
        }
    }

    /// The sources of set `set` that give role `role`.
    pub fn role_sources(&self, set: usize, role: Role) -> Vec<usize> {
        self.sets[set]
            .sources
            .iter()
            .copied()
            .filter(|i| self.layout(*i).outputs().contains(&role))
            .collect()
    }

    /// The stem a set's default name comes from: its first source's, without prefix and
    /// suffixes (C5).
    pub fn set_base(&self, set: usize) -> &str {
        &self.stems[self.sets[set].sources[0]].base
    }

    /// Whether `image` has a pixel with alpha below 0.5. An image that can't be decoded has
    /// none.
    fn has_cut_alpha(&self, probes: &mut Probes, image: usize, memo: &Memo) -> bool {
        let file = &self.images[image].path;
        let stamp = probes.probe(file);
        let path = probes.root().join(file);
        memo.cut_alpha
            .get(&path, stamp, read_cut_alpha)
            .unwrap_or(false)
    }
}

/// What a Unity pack's files say (C7 step 2), read once per check for a pack with a model.
#[derive(Debug, Default)]
pub struct UnityPack {
    /// The pack's indexed files by the GUID their `.meta` gives them
    by_guid: HashMap<String, String>,
    /// Each `.mat` file of the pack, by path
    materials: BTreeMap<String, unity::Material>,
}

impl UnityPack {
    /// Reads the `.meta` of each of `files` (relative to the library root of `probes`, which
    /// stamps each) and each `.mat` among them, each only when it changed since `memo` last
    /// read it.
    pub fn read(files: &[String], probes: &mut Probes, memo: &Memo) -> Self {
        let mut pack = UnityPack::default();
        for file in files {
            let meta = format!("{file}.meta");
            let stamp = probes.probe(&meta);
            let guid = memo
                .meta_guids
                .get(&probes.root().join(&meta), stamp, |path| {
                    let text = std::fs::read_to_string(path).ok()?;
                    unity::meta_guid(&text)
                });
            if let Some(guid) = guid.flatten() {
                pack.by_guid.insert(guid, file.clone());
            }
            if extension_of(file).eq_ignore_ascii_case("mat") {
                let stamp = probes.probe(file);
                let mat = memo
                    .materials
                    .get(&probes.root().join(file), stamp, |path| {
                        let text = std::fs::read_to_string(path).ok()?;
                        Some(unity::read_material(&text))
                    });
                if let Some(mat) = mat.flatten() {
                    pack.materials.insert(file.clone(), mat);
                }
            }
        }
        pack
    }

    /// The `.mat` slot `slot` of the model at `fbx` uses: the one the model's `.fbx.meta` remaps
    /// it to, else the pack's `.mat` named like it, ignoring case, nearest the model first. When
    /// that is missing or has no textures, an `MI_X` slot, or one that found an `MI_X.mat`,
    /// uses the pack's `M_X.mat` when it has textures (`unity::twin_name`), as the import's
    /// converter does.
    fn material(
        &self,
        remap: &BTreeMap<String, String>,
        fbx: &str,
        slot: &str,
    ) -> Option<&unity::Material> {
        let named = |name: &str| {
            self.materials
                .iter()
                .filter(|(path, _)| stem_of(path).eq_ignore_ascii_case(name))
                .min_by_key(|(path, _)| {
                    (folder_rank(dir_of(fbx), dir_of(path)), path.to_lowercase())
                })
        };
        let found = remap
            .get(slot)
            .and_then(|guid| self.by_guid.get(guid))
            .and_then(|path| self.materials.get_key_value(path))
            .or_else(|| named(slot));
        if found.is_some_and(|(_, mat)| !mat.textures.is_empty()) {
            return found.map(|(_, mat)| mat);
        }
        let names = std::iter::once(slot).chain(found.map(|(path, _)| stem_of(path)));
        names
            .filter_map(unity::twin_name)
            .find_map(|twin| named(&twin).filter(|(_, mat)| !mat.textures.is_empty()))
            .or(found)
            .map(|(_, mat)| mat)
    }
}

/// The source of an inferred texture (D11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// The FBX's texture reference
    Fbx,
    /// A Unity `.mat`
    Unity,
    /// A role suffix on an image named like the slot or the model
    Suffix,
    /// An image with the model's stem, as BaseColor
    Stem,
    /// Your pick in the Game tab (C4)
    Yours,
}

/// A material's texture in one role: the texture set that fills it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    /// The set's index in its pack's `PackImages`
    #[serde(skip)]
    pub set: usize,
    pub via: Via,
    /// The source the role is bound by: the image you picked, else the first of `files`
    pub source: String,
    /// The set's default name (D24, C5), or yours
    pub asset_name: String,
    /// The set's sources that give the role, relative to the library root, never empty
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    Opaque,
    Cutout,
}

/// Your edits to one material slot (C4): its name, its surface, and a texture per role, where
/// `None` is "no texture in this role" and a value is the asset id of a source of a texture set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotEdits {
    pub name: Option<String>,
    pub surface: Option<Surface>,
    pub textures: BTreeMap<Role, Option<String>>,
}

/// What inference alone gives a material, before your edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inferred {
    /// The slot's default name (D22)
    pub name: String,
    pub surface: Surface,
    pub textures: BTreeMap<Role, Binding>,
}

/// One material of a model (C7), as the export uses it: what was inferred, with your edits
/// (C4) in its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Material {
    pub slot: String,
    pub name: String,
    pub surface: Surface,
    /// Its BaseColor has alpha below 0.5, and neither a Unity material nor you set the surface:
    /// a suggestion, which exports opaque until you accept it (D23)
    pub cutout_suggested: bool,
    /// The slot the export adds for a kept mesh with no material (C9 step 2)
    pub added: bool,
    pub textures: BTreeMap<Role, Binding>,
    #[serde(skip)]
    pub inferred: Inferred,
    #[serde(skip)]
    pub yours: SlotEdits,
    /// Why a texture you picked can't be used, each a problem that refuses the export
    #[serde(skip)]
    pub unfilled: Vec<String>,
}

/// FBX texture reference types, in the order their answers are taken, with the layout each
/// gives an image whose suffix names none.
const REFERENCE_TYPES: [(&str, Layout); 7] = [
    ("baseColor", Layout::Role(Role::BaseColor)),
    ("normal", Layout::Role(Role::Normal)),
    ("metalness", Layout::Metallic),
    ("roughness", Layout::Roughness),
    ("occlusion", Layout::Role(Role::Occlusion)),
    ("emissive", Layout::Role(Role::Emission)),
    ("height", Layout::Role(Role::Height)),
];

/// Unity texture properties in the order their answers are taken (C7 step 2).
const UNITY_PROPERTIES: [&str; 12] = [
    "_BaseMap",
    "_MainTex",
    "_BaseColorMap",
    "_BumpMap",
    "_NormalMap",
    "_MetallicGlossMap",
    "_MaskMap",
    "_OcclusionMap",
    "_EmissionMap",
    "_EmissiveColorMap",
    "_ParallaxMap",
    "_HeightMap",
];

/// `reference` (a path, `\` read as `/`) joined to `dir` lexically, or `None` when it
/// climbs above the library root.
fn join_lexically(dir: &str, reference: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in reference.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The image an FBX texture reference names (C7 step 1), as `textures.py` resolves it: the
/// given path, then the relative path from the FBX's folder, then by file name within the pack,
/// nearest the FBX first. Only the pack's indexed images are found, so nothing outside the
/// library and the pack is.
fn resolve(
    images: &PackImages,
    root: &Path,
    fbx: &str,
    reference: &crate::export::fbx_facts::TextureRef,
) -> Option<usize> {
    if let Some(given) = &reference.file {
        let given = given.replace('\\', "/");
        let roots = [Some(root.to_path_buf()), std::fs::canonicalize(root).ok()];
        let found = roots.iter().flatten().find_map(|r| {
            let relative = Path::new(&given).strip_prefix(r).ok()?.to_str()?;
            images.find(&join_lexically("", relative)?)
        });
        if found.is_some() {
            return found;
        }
    }
    if let Some(relative) = &reference.relative {
        let found =
            join_lexically(dir_of(fbx), relative).and_then(|p| images.find_ignoring_case(&p));
        if found.is_some() {
            return found;
        }
    }
    let name = [&reference.relative, &reference.file]
        .into_iter()
        .flatten()
        .map(|r| r.rsplit(['/', '\\']).next().unwrap_or(r))
        .find(|n| !n.is_empty())?;
    let (stem, extension) = (stem_of(name), extension_of(name));
    (0..images.images.len())
        .filter(|i| stem_of(&images.images[*i].path).eq_ignore_ascii_case(stem))
        .min_by_key(|i| {
            let path = &images.images[*i].path;
            (
                folder_rank(dir_of(fbx), dir_of(path)),
                !extension_of(path).eq_ignore_ascii_case(extension),
                path.to_lowercase(),
            )
        })
}

/// What one slot has learnt so far: the set answering each role, and whether a Unity material
/// said cutout.
#[derive(Default)]
struct Answers {
    textures: BTreeMap<Role, (usize, Via)>,
    cutout: bool,
}

impl Answers {
    /// Takes `set` for the roles `layout` gives (D11): a slot takes every role from the first
    /// source with an answer, so once one source has answered, a later one adds nothing.
    fn answer(&mut self, layout: Layout, set: usize, via: Via) {
        for role in layout.outputs() {
            self.answer_role(*role, set, via);
        }
    }

    /// Takes `set` for `role`, unless an earlier source answered the slot or this one already
    /// answered the role.
    fn answer_role(&mut self, role: Role, set: usize, via: Via) {
        let earlier = self.textures.values().any(|(_, v)| *v != via);
        if !earlier {
            self.textures.entry(role).or_insert((set, via));
        }
    }
}

/// A model of a domain, in its pack.
pub struct DomainModel<'a, K> {
    /// The key of its pack's images among the catalogs `domain` is given
    pub pack: K,
    /// Its library's index among the `Probes` `domain` is given
    pub library: usize,
    /// Its pack's Unity files, in a Unity pack
    pub unity: Option<&'a UnityPack>,
    /// The grid item, relative to the library root
    pub item_path: &'a str,
    /// The FBX it exports from (A5)
    pub fbx_path: &'a str,
    pub facts: &'a FbxFacts,
    /// Its `assetName`, after which the sets only it uses are named (D24)
    pub asset_name: String,
    /// Your edits to its slots, by slot name (C4)
    pub edits: BTreeMap<String, SlotEdits>,
}

impl<K> DomainModel<'_, K> {
    /// Its slots (C7): the kept meshes' each once, then the one the export adds for a kept mesh
    /// with no material, with whether it is that one.
    fn slots(&self) -> Vec<(String, bool)> {
        let mut slots: Vec<String> = Vec::new();
        for slot in &self.facts.slots {
            if !slots.contains(&slot.name) {
                slots.push(slot.name.clone());
            }
        }
        let added = self
            .facts
            .kept_mesh_without_material
            .then(|| added_material(slots.iter().map(String::as_str)));
        let kept = slots.into_iter().map(|s| (s, false));
        kept.chain(added.map(|a| (a, true))).collect()
    }

    /// In a Unity pack, its `.fbx.meta`'s material remap, the file stamped in `probes`.
    fn remap(&self, probes: &mut Probes) -> BTreeMap<String, String> {
        if self.unity.is_none() {
            return BTreeMap::new();
        }
        let meta = format!("{}.meta", self.fbx_path);
        probes.probe(&meta);
        std::fs::read_to_string(probes.root().join(meta))
            .map(|meta| unity::material_remap(&meta))
            .unwrap_or_default()
    }
}

/// The default name of each texture set a domain's models use (D24, C5).
pub struct SetNames<K> {
    names: HashMap<(K, usize), String>,
}

impl<K: Copy + Eq + Hash> SetNames<K> {
    /// The default name of set `set` of the pack `pack`: what the models using it give it, else,
    /// used by none, its stem without prefix and suffixes.
    pub fn name(&self, catalogs: &HashMap<K, PackImages>, pack: K, set: usize) -> String {
        self.names
            .get(&(pack, set))
            .cloned()
            .unwrap_or_else(|| pascal(catalogs[&pack].set_base(set)))
    }
}

/// Infers the materials of a domain's `models` (C7), each model's in the order given, whose packs'
/// images are `catalogs`, reading files through `memo` and stamping each in its library's
/// `probes` (by `DomainModel::library`), and names the sets they use (D24). It reads in two passes, so no
/// model's result depends on the others' order: first every FBX reference and Unity material the
/// models name says what its image holds (`PackImages::hint`), then every slot is answered from
/// the layouts that gives. So every binding names its set's files that give its role, and
/// never none.
pub fn domain<K: Copy + Eq + Hash>(
    catalogs: &mut HashMap<K, PackImages>,
    models: &[DomainModel<K>],
    probes: &mut [&mut Probes],
    memo: &Memo,
) -> (Vec<Vec<Material>>, SetNames<K>) {
    let remaps: Vec<BTreeMap<String, String>> =
        models.iter().map(|m| m.remap(probes[m.library])).collect();
    for (model, remap) in models.iter().zip(&remaps) {
        let images = catalogs.get_mut(&model.pack).expect("a model's pack");
        hint(images, model, remap, probes[model.library].root());
    }
    let drafts: Vec<Vec<Draft>> = models
        .iter()
        .zip(&remaps)
        .map(|(model, remap)| {
            let images = &catalogs[&model.pack];
            draft(images, model, remap, probes[model.library], memo)
        })
        .collect();

    // Each set's users, as (model, first material using it, roles)
    let mut users: HashMap<(K, usize), Vec<SetUse>> = HashMap::new();
    for (m, (model, drafts)) in models.iter().zip(&drafts).enumerate() {
        for draft in drafts {
            let mut roles: BTreeMap<usize, Vec<Role>> = BTreeMap::new();
            for (role, (set, _)) in &draft.textures {
                roles.entry(*set).or_default().push(*role);
            }
            for (set, roles) in roles {
                let name = draft.name();
                users
                    .entry((model.pack, set))
                    .or_default()
                    .push((m, name, roles));
            }
        }
    }
    let model_names: Vec<String> = models.iter().map(|m| m.asset_name.clone()).collect();
    let model_sets = |m: usize, role: Role| {
        let sets: std::collections::HashSet<usize> = drafts[m]
            .iter()
            .filter_map(|d| d.textures.get(&role).map(|(set, _)| *set))
            .collect();
        sets.len()
    };
    let names: HashMap<(K, usize), String> = users
        .iter()
        .map(|((pack, set), uses)| {
            let name = set_name(&catalogs[pack], *set, uses, &model_names, model_sets);
            ((*pack, *set), name)
        })
        .collect();

    let set_names = SetNames { names };
    let materials = models
        .iter()
        .zip(drafts)
        .map(|(model, drafts)| {
            let images = &catalogs[&model.pack];
            // Answered from final layouts, a role always has a file, and a pick that gives none
            // is unfilled; the filter keeps the invariant should that ever change
            let bind = |role: Role, set: usize, via: Via, source: Option<usize>| {
                let files = images.role_sources(set, role);
                let source = source.or(files.first().copied())?;
                Some(Binding {
                    set,
                    via,
                    source: images.images[source].id.clone(),
                    asset_name: set_names.name(catalogs, model.pack, set),
                    files: files
                        .iter()
                        .map(|i| images.images[*i].path.clone())
                        .collect(),
                })
            };
            drafts
                .into_iter()
                .map(|draft| {
                    let textures = (draft.textures.iter())
                        .filter_map(|(role, (set, via))| {
                            let picked = draft.picked.get(role).copied();
                            Some((*role, bind(*role, *set, *via, picked)?))
                        })
                        .collect();
                    let inferred_textures = (draft.inferred.iter())
                        .filter_map(|(role, (set, via))| {
                            Some((*role, bind(*role, *set, *via, None)?))
                        })
                        .collect();
                    let inferred_surface = if draft.cutout {
                        Surface::Cutout
                    } else {
                        Surface::Opaque
                    };
                    Material {
                        name: draft.name(),
                        surface: draft.edits.surface.unwrap_or(inferred_surface),
                        cutout_suggested: draft.cutout_suggested,
                        added: draft.added,
                        textures,
                        inferred: Inferred {
                            name: pascal(&draft.slot),
                            surface: inferred_surface,
                            textures: inferred_textures,
                        },
                        yours: draft.edits,
                        unfilled: draft.unfilled,
                        slot: draft.slot,
                    }
                })
                .collect()
        })
        .collect();
    (materials, set_names)
}

/// Records what `model`'s FBX references and Unity materials say each image they name holds
/// (C7 steps 1 and 2), whether or not a slot ends up taking it.
fn hint<K>(
    images: &mut PackImages,
    model: &DomainModel<K>,
    remap: &BTreeMap<String, String>,
    root: &Path,
) {
    for slot in &model.facts.slots {
        for (type_rank, (kind, layout)) in REFERENCE_TYPES.into_iter().enumerate() {
            let refs = slot.textures.get(kind).into_iter().flatten();
            let found: Vec<usize> = refs
                .filter_map(|r| resolve(images, root, model.fbx_path, r))
                .collect();
            // Each type's first reference ranks by its type, as it always has. A later one
            // ranks below every first one, so it never changes the layout a first reference
            // gives an image, yet an image with no suffix takes its own type's layout from it
            // rather than BaseColor's (`draft` step 1 reads later references too).
            for (position, image) in found.into_iter().enumerate() {
                let later = if position == 0 {
                    0
                } else {
                    REFERENCE_TYPES.len()
                };
                let strong = false;
                images.hint(
                    image,
                    Hint {
                        layout,
                        strong,
                        rank: later + type_rank,
                    },
                );
            }
        }
    }
    let Some(unity) = model.unity else { return };
    for (slot, _) in model.slots() {
        let Some(mat) = unity.material(remap, model.fbx_path, &slot) else {
            continue;
        };
        for (rank, property) in UNITY_PROPERTIES.into_iter().enumerate() {
            let image = mat
                .textures
                .get(property)
                .and_then(|guid| unity.by_guid.get(guid))
                .and_then(|path| images.find(path));
            if let (Some(image), Some(layout)) = (image, unity::property_layout(property)) {
                let strong = true;
                images.hint(
                    image,
                    Hint {
                        layout,
                        strong,
                        rank,
                    },
                );
            }
        }
    }
}

/// One slot, answered and with your edits, before the domain's sets are named.
struct Draft {
    slot: String,
    added: bool,
    /// Whether a Unity material said cutout
    cutout: bool,
    cutout_suggested: bool,
    /// The set and source of each role, as inferred
    inferred: BTreeMap<Role, (usize, Via)>,
    /// The set and source of each role, your picks in place of the inferred ones
    textures: BTreeMap<Role, (usize, Via)>,
    /// The image you picked for each role you picked one for
    picked: BTreeMap<Role, usize>,
    unfilled: Vec<String>,
    edits: SlotEdits,
}

impl Draft {
    /// The material's name: yours, else the slot's default (D22)
    fn name(&self) -> String {
        (self.edits.name.clone()).unwrap_or_else(|| pascal(&self.slot))
    }
}

/// Answers each slot of `model` from the first source with an answer (D11), reading each
/// image's layout as every model's hints left it.
fn draft<K>(
    images: &PackImages,
    model: &DomainModel<K>,
    remap: &BTreeMap<String, String>,
    probes: &mut Probes,
    memo: &Memo,
) -> Vec<Draft> {
    let root = probes.root().to_path_buf();
    let mut drafts = Vec::new();
    for (slot, added) in model.slots() {
        let mut answers = Answers::default();

        // 1. The FBX's references, each image giving the roles of its own layout, so an image
        // referenced as two types gives the roles of its layout only. Each type's first
        // reference answers first, as it always has; then the later references of every type
        // fill only the roles still empty, so a base color listed after a mask map under one
        // type still answers BaseColor, and never displaces another type's first reference
        let references = model.facts.slots.iter().find(|s| s.name == slot);
        let found: Vec<Vec<usize>> = REFERENCE_TYPES
            .iter()
            .map(|(kind, _)| {
                let refs = references.and_then(|s| s.textures.get(*kind));
                refs.into_iter()
                    .flatten()
                    .filter_map(|r| resolve(images, &root, model.fbx_path, r))
                    .collect()
            })
            .collect();
        let firsts = found.iter().filter_map(|of_type| of_type.first());
        let laters = found.iter().flat_map(|of_type| of_type.iter().skip(1));
        for &image in firsts.chain(laters) {
            answers.answer(images.layout(image), images.set_of[image], Via::Fbx);
        }

        // 2. A Unity material, whose alpha clip sets the surface whichever source answered
        let mat = model
            .unity
            .and_then(|u| Some((u, u.material(remap, model.fbx_path, &slot)?)));
        if let Some((unity, mat)) = mat {
            answers.cutout = mat.alpha_clip;
            for property in UNITY_PROPERTIES {
                let image = mat
                    .textures
                    .get(property)
                    .and_then(|guid| unity.by_guid.get(guid))
                    .and_then(|path| images.find(path));
                if let Some(image) = image {
                    answers.answer(images.layout(image), images.set_of[image], Via::Unity);
                }
            }
        }

        // 3. Suffixes on images named like the slot, then like the model
        let model_stem = stem_of(model.item_path);
        let mut keys = vec![match_key(&slot), match_key(model_stem)];
        keys.dedup();
        for key in keys.into_iter().filter(|k| !k.is_empty()) {
            // Each role from one set, chosen by its folder
            let mut best: BTreeMap<Role, ((usize, String), usize)> = BTreeMap::new();
            for (i, stem) in images.stems.iter().enumerate() {
                if stem.layout.is_none() || images.keys[i] != key {
                    continue;
                }
                let rank = folder_rank(dir_of(model.fbx_path), dir_of(&images.images[i].path));
                for role in images.layout(i).outputs() {
                    let entry = best
                        .entry(*role)
                        .or_insert((rank.clone(), images.set_of[i]));
                    if rank < entry.0 {
                        *entry = (rank.clone(), images.set_of[i]);
                    }
                }
            }
            for (role, (_, set)) in best {
                answers.answer_role(role, set, Via::Suffix);
            }
        }

        // 4. An image beside the model with its stem, as BaseColor, when no other source
        // answered
        if answers.textures.is_empty() {
            let beside = [model.item_path, model.fbx_path];
            let same_stem = (0..images.images.len())
                .filter(|i| {
                    let path = &images.images[*i].path;
                    beside.iter().any(|m| {
                        dir_of(m) == dir_of(path) && stem_of(m).eq_ignore_ascii_case(stem_of(path))
                    })
                })
                .min_by_key(|i| images.images[*i].path.to_lowercase());
            if let Some(image) = same_stem {
                if images.layout(image).outputs().contains(&Role::BaseColor) {
                    let layout = Layout::Role(Role::BaseColor);
                    answers.answer(layout, images.set_of[image], Via::Stem);
                }
            }
        }

        // 5. Your edits (C4): each role you picked a texture for, or none, in place of the
        // inferred one
        let edits = model.edits.get(&slot).cloned().unwrap_or_default();
        let inferred = answers.textures.clone();
        let mut textures = answers.textures;
        let mut picked = BTreeMap::new();
        let mut unfilled = Vec::new();
        for (role, pick) in &edits.textures {
            textures.remove(role);
            let Some(id) = pick else { continue };
            let role_name = role.as_str();
            match images.images.iter().position(|i| &i.id == id) {
                None => unfilled.push(format!(
                    "its material {slot} has a {role_name} you picked that is no longer an image of its pack: pick another in its Game tab, or reset it"
                )),
                Some(image) if !images.layout(image).outputs().contains(role) => {
                    unfilled.push(format!(
                        "its material {slot} has {} picked as its {role_name}, but that image's layout gives no {role_name}: change its layout in its Game tab, or pick another",
                        images.images[image].path
                    ))
                }
                Some(image) => {
                    textures.insert(*role, (images.set_of[image], Via::Yours));
                    picked.insert(*role, image);
                }
            }
        }

        let cutout_suggested = edits.surface.is_none()
            && !answers.cutout
            && textures.get(&Role::BaseColor).is_some_and(|(set, _)| {
                images
                    .role_sources(*set, Role::BaseColor)
                    .into_iter()
                    .any(|i| images.has_cut_alpha(probes, i, memo))
            });
        drafts.push(Draft {
            slot,
            added,
            cutout: answers.cutout,
            cutout_suggested,
            inferred,
            textures,
            picked,
            unfilled,
            edits,
        });
    }
    drafts
}

/// One model's use of a texture set: the model's index, the name of the first material using
/// the set, and the roles the model uses it in.
type SetUse = (usize, String, Vec<Role>);

/// A texture set's default name (D24, C5): the model's `assetName` when one model uses it, or
/// `<AssetName><MaterialName>` when that model has more than one set in a role this set fills
/// for it, else its stem without prefix and suffixes.
fn set_name(
    images: &PackImages,
    set: usize,
    users: &[SetUse],
    model_names: &[String],
    model_sets: impl Fn(usize, Role) -> usize,
) -> String {
    let mut models: Vec<usize> = users.iter().map(|(m, _, _)| *m).collect();
    models.sort_unstable();
    models.dedup();
    match models.as_slice() {
        [model] => {
            let crowded = users
                .iter()
                .flat_map(|(_, _, roles)| roles)
                .any(|role| model_sets(*model, *role) > 1);
            let name = &model_names[*model];
            if crowded {
                format!("{name}{}", users[0].1)
            } else {
                name.clone()
            }
        }
        _ => pascal(images.set_base(set)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::fbx_facts::{Slot, TextureRef};

    const FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/game-export/library"
    );

    fn root() -> &'static Path {
        Path::new(FIXTURE)
    }

    /// The indexed images of the fixture pack at `pack`, as the watcher sees them.
    fn pack_images(pack: &str) -> PackImages {
        let images = walkdir::WalkDir::new(root().join(pack))
            .into_iter()
            .map(Result::unwrap)
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(root())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .filter(|p| {
                let ext = extension_of(p).to_ascii_lowercase();
                ["png", "jpg", "tga", "exr", "psd"].contains(&ext.as_str())
            })
            .map(|path| Image {
                id: path.clone(),
                path,
            })
            .collect();
        PackImages::new(images)
    }

    fn pack_files(pack: &str) -> Vec<String> {
        walkdir::WalkDir::new(root().join(pack))
            .into_iter()
            .map(Result::unwrap)
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(root())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .filter(|p| !p.ends_with(".meta"))
            .collect()
    }

    fn fixture_facts(path: &str) -> FbxFacts {
        let all: HashMap<String, FbxFacts> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/game-export/fbx_facts.json"
        )))
        .unwrap();
        all[path].clone()
    }

    /// Each material of the fixture model at `path` as (slot, name, surface, suggested, added,
    /// role -> (set's first file, via)).
    fn infer(pack: &str, path: &str) -> (PackImages, Vec<Material>) {
        let images = pack_images(pack);
        let facts = fixture_facts(path);
        let unity = path.starts_with("Unity Moss").then(|| {
            UnityPack::read(
                &pack_files(pack),
                &mut Probes::new(root()),
                &Memo::default(),
            )
        });
        one(images, unity.as_ref(), path, &facts)
    }

    /// `domain` over the one model at `path` with `facts`, whose pack's images are `images`.
    fn one(
        images: PackImages,
        unity: Option<&UnityPack>,
        path: &str,
        facts: &FbxFacts,
    ) -> (PackImages, Vec<Material>) {
        let mut catalogs = HashMap::from([(0, images)]);
        let model = DomainModel {
            pack: 0,
            library: 0,
            unity,
            item_path: path,
            fbx_path: path,
            facts,
            asset_name: pascal(stem_of(path)),
            edits: BTreeMap::new(),
        };
        let (mut materials, _) = domain(
            &mut catalogs,
            &[model],
            &mut [&mut Probes::new(root())],
            &Memo::default(),
        );
        (catalogs.remove(&0).unwrap(), materials.remove(0))
    }

    /// `material`'s textures as role -> (the set's sources giving it, via).
    fn textures(images: &PackImages, material: &Material) -> Vec<(Role, Vec<String>, Via)> {
        material
            .textures
            .iter()
            .map(|(role, b)| {
                let files = images
                    .role_sources(b.set, *role)
                    .into_iter()
                    .map(|i| images.images[i].path.clone())
                    .collect();
                (*role, files, b.via)
            })
            .collect()
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn images_group_into_sets_by_folder_and_stem() {
        let images = pack_images("Dungeon Props");
        let set_files = |path: &str| -> Vec<&str> {
            let set = images.set_of[images.find(path).unwrap()];
            images.sets[set]
                .sources
                .iter()
                .map(|i| images.images[*i].path.as_str())
                .collect()
        };
        assert_eq!(
            set_files("Dungeon Props/Rocks/T_Rock_M.png"),
            [
                "Dungeon Props/Rocks/T_Rock_M.png",
                "Dungeon Props/Rocks/T_Rock_N_DX.png",
                "Dungeon Props/Rocks/T_Rock_R.png",
            ]
        );
        assert_eq!(
            set_files("Dungeon Props/Textures/T_StoneFloor_N.png"),
            [
                "Dungeon Props/Textures/T_StoneFloor_D.png",
                "Dungeon Props/Textures/T_StoneFloor_N.png",
            ]
        );
        // One set per folder: the 1K and 4K normal maps aren't one
        assert_eq!(
            set_files("Dungeon Props/Textures/1K/T_Crate_N.png"),
            ["Dungeon Props/Textures/1K/T_Crate_N.png"]
        );
        // An image with no role suffix is a BaseColor set of its own
        let mattress = images
            .find("Dungeon Props/Textures/mattress_01.png")
            .unwrap();
        assert_eq!(set_files("Dungeon Props/Textures/mattress_01.png").len(), 1);
        assert_eq!(images.layout(mattress), Layout::Role(Role::BaseColor));

        // T_Rock_N_DX is the Rock set's Normal, in DirectX whatever the pack says (D14)
        let rock_n = images.find("Dungeon Props/Rocks/T_Rock_N_DX.png").unwrap();
        assert_eq!(images.layout(rock_n), Layout::Role(Role::Normal));
        assert_eq!(
            images.convention(rock_n, Convention::OpenGl),
            Convention::DirectX
        );
        assert_eq!(pascal(images.set_base(images.set_of[rock_n])), "Rock");
        let rock = images.set_of[rock_n];
        assert_eq!(
            images.role_sources(rock, Role::MetallicSmoothness).len(),
            2,
            "R and M merge into one MetallicSmoothness"
        );
    }

    #[test]
    fn fbx_references_resolve_inside_the_pack() {
        // The fixture's absolute paths are another checkout's, so the relative ones resolve
        let (images, pillar) = infer("Dungeon Props", "Dungeon Props/Models/SM_Pillar.fbx");
        let stone = &pillar[0];
        assert_eq!(
            (stone.slot.as_str(), stone.name.as_str()),
            ("Stone", "Stone")
        );
        assert_eq!(
            textures(&images, stone),
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_StoneFloor_D.png"]),
                    Via::Fbx
                ),
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_StoneFloor_N.png"]),
                    Via::Fbx
                ),
            ]
        );
        // Moss has no reference, and no image is named like it or the pillar in this pack
        assert_eq!(pillar[1].slot, "Moss");
        assert!(pillar[1].textures.is_empty());
        assert_eq!(pillar.len(), 2);

        // A reference by absolute path inside the library, and one found only by its name
        let images = pack_images("Dungeon Props");
        let absolute = root().join("Dungeon Props/Textures/T_Wall_N_DX.png");
        let facts = FbxFacts {
            slots: vec![Slot {
                name: "Wall".into(),
                textures: BTreeMap::from([
                    (
                        "normal".to_string(),
                        vec![TextureRef {
                            file: Some(absolute.display().to_string()),
                            relative: Some("nowhere/T_Wall_N_DX.png".into()),
                        }],
                    ),
                    (
                        "baseColor".to_string(),
                        vec![TextureRef {
                            file: Some("C:\\Art\\textures\\t_wall_d.png".into()),
                            relative: Some("..\\..\\t_wall_d.png".into()),
                        }],
                    ),
                    (
                        // Outside the pack: never found
                        "emissive".to_string(),
                        vec![TextureRef {
                            file: None,
                            relative: Some("../../../Kenney Crates/crate_wood.png".into()),
                        }],
                    ),
                ]),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let (images, wall) = one(images, None, "Dungeon Props/Models/SM_Wall.fbx", &facts);
        assert_eq!(
            textures(&images, &wall[0]),
            [
                // By name, ignoring case and extension: the JPG
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_Wall_D.jpg"]),
                    Via::Fbx
                ),
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_Wall_N_DX.png"]),
                    Via::Fbx
                ),
            ]
        );
    }

    #[test]
    fn every_reference_of_a_type_answers_the_roles_of_its_own_layout() {
        // As DungeonKit's LargeWall6x9 (slot MI_RockTiles): its FBX lists a packed mask map first
        // under baseColor, then the base color itself, so the first reference alone gives no
        // BaseColor, and under normal its normal map, then a second one (its macro normal)
        let images = pack_images("Dungeon Props");
        let reference = |name: &str| TextureRef {
            file: None,
            relative: Some(format!("../Textures/{name}")),
        };
        let facts = FbxFacts {
            slots: vec![Slot {
                name: "Wall".into(),
                textures: BTreeMap::from([
                    (
                        "baseColor".to_string(),
                        vec![reference("T_Guard_AORM.png"), reference("T_Wall_D.jpg")],
                    ),
                    (
                        "normal".to_string(),
                        vec![
                            reference("T_Wall_N_DX.png"),
                            reference("T_StoneFloor_N.png"),
                        ],
                    ),
                ]),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let (images, wall) = one(images, None, "Dungeon Props/Models/SM_Wall.fbx", &facts);
        let roles: Vec<(Role, Vec<String>)> = textures(&images, &wall[0])
            .into_iter()
            .map(|(role, paths, via)| {
                assert_eq!(via, Via::Fbx, "{role:?}");
                (role, paths)
            })
            .collect();
        assert_eq!(
            roles,
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_Wall_D.jpg"])
                ),
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_Wall_N_DX.png"])
                ),
                (
                    Role::MetallicSmoothness,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"])
                ),
                (
                    Role::Occlusion,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"])
                ),
            ]
        );
    }

    #[test]
    fn a_later_reference_never_displaces_another_type_s_first_one() {
        // A second normal map listed under baseColor, after the base color itself, and the
        // slot's own normal reference: Normal is the normal reference's, as it was when only
        // first references counted
        let images = pack_images("Dungeon Props");
        let reference = |name: &str| TextureRef {
            file: None,
            relative: Some(format!("../Textures/{name}")),
        };
        let facts = FbxFacts {
            slots: vec![Slot {
                name: "Wall".into(),
                textures: BTreeMap::from([
                    (
                        "baseColor".to_string(),
                        vec![reference("T_Wall_D.jpg"), reference("T_Wall_N_DX.png")],
                    ),
                    ("normal".to_string(), vec![reference("T_StoneFloor_N.png")]),
                ]),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let (images, wall) = one(images, None, "Dungeon Props/Models/SM_Wall.fbx", &facts);
        assert_eq!(
            textures(&images, &wall[0]),
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_Wall_D.jpg"]),
                    Via::Fbx
                ),
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_StoneFloor_N.png"]),
                    Via::Fbx
                ),
            ]
        );
    }

    #[test]
    fn a_later_reference_with_no_suffix_takes_its_own_type_s_layout() {
        // Only a mask map under baseColor, and an image with no suffix as the second normal
        // reference: it is a normal map, so BaseColor stays empty rather than taking it
        let images = pack_images("Dungeon Props");
        let reference = |name: &str| TextureRef {
            file: None,
            relative: Some(format!("../Textures/{name}")),
        };
        let facts = FbxFacts {
            slots: vec![Slot {
                name: "Wall".into(),
                textures: BTreeMap::from([
                    ("baseColor".to_string(), vec![reference("T_Guard_AORM.png")]),
                    (
                        "normal".to_string(),
                        vec![reference("T_Wall_N_DX.png"), reference("mattress_01.png")],
                    ),
                ]),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let (images, wall) = one(images, None, "Dungeon Props/Models/SM_Wall.fbx", &facts);
        let mattress = images
            .find("Dungeon Props/Textures/mattress_01.png")
            .unwrap();
        assert_eq!(images.layout(mattress), Layout::Role(Role::Normal));
        let roles: Vec<(Role, Vec<String>)> = textures(&images, &wall[0])
            .into_iter()
            .map(|(role, paths, _)| (role, paths))
            .collect();
        assert_eq!(
            roles,
            [
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_Wall_N_DX.png"])
                ),
                (
                    Role::MetallicSmoothness,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"])
                ),
                (
                    Role::Occlusion,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"])
                ),
            ]
        );
    }

    #[test]
    fn suffixes_find_the_slots_and_the_models_maps() {
        // By the slot's name: Iron's base color, and a Roughness and Metallic pair
        let (images, gate) = infer("Dungeon Props", "Dungeon Props/Models/SM_Gate.fbx");
        assert_eq!(
            textures(&images, &gate[0]),
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_Iron_D.png"]),
                    Via::Suffix
                ),
                (
                    Role::MetallicSmoothness,
                    paths(&[
                        "Dungeon Props/Textures/T_Iron_M.png",
                        "Dungeon Props/Textures/T_Iron_R.png"
                    ]),
                    Via::Suffix
                ),
            ]
        );
        assert_eq!(gate[0].surface, Surface::Opaque);
        assert!(!gate[0].cutout_suggested);

        // By the model's name: a cut-out base color is a suggestion, and AORM splits
        let (images, guard) = infer("Dungeon Props", "Dungeon Props/Models/SK_Guard.fbx");
        let cloth = &guard[0];
        assert_eq!(cloth.slot, "Cloth");
        assert_eq!(
            textures(&images, cloth),
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_Guard_D.png"]),
                    Via::Suffix
                ),
                (
                    Role::MetallicSmoothness,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"]),
                    Via::Suffix
                ),
                (
                    Role::Occlusion,
                    paths(&["Dungeon Props/Textures/T_Guard_AORM.png"]),
                    Via::Suffix
                ),
            ]
        );
        assert_eq!(
            cloth.surface,
            Surface::Opaque,
            "a suggestion exports opaque"
        );
        assert!(cloth.cutout_suggested);

        // A JPG base color
        let (images, stool) = infer("Dungeon Props", "Dungeon Props/Models/SM_Stool.fbx");
        assert_eq!(
            textures(&images, &stool[0]),
            [(
                Role::BaseColor,
                paths(&["Dungeon Props/Textures/T_Stool_D.jpg"]),
                Via::Suffix
            )]
        );
    }

    #[test]
    fn the_crate_binds_the_1k_normal_map_by_folder_on_every_run() {
        for _ in 0..20 {
            let (images, crate_) = infer("Dungeon Props", "Dungeon Props/Models/SM_Crate.fbx");
            assert_eq!(
                textures(&images, &crate_[0]),
                [(
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/1K/T_Crate_N.png"]),
                    Via::Suffix
                )]
            );
        }
    }

    #[test]
    fn the_models_own_folder_wins_then_the_nearest() {
        assert!(
            folder_rank("Kit/Models", "Kit/Models") < folder_rank("Kit/Models", "Kit/Textures")
        );
        assert!(
            folder_rank("Kit/Models", "Kit/Textures")
                < folder_rank("Kit/Models", "Kit/Textures/1K")
        );
        assert!(
            folder_rank("Kit/Models", "Kit/Textures/1K")
                < folder_rank("Kit/Models", "Kit/Textures/4K")
        );
        assert_eq!(folder_distance("", "a/b"), 2);
        assert_eq!(folder_distance("a/b", "a/c/d"), 3);
    }

    #[test]
    fn an_image_with_the_models_stem_is_the_added_slots_base_color() {
        let (images, boulder) = infer("Dungeon Props", "Dungeon Props/Models/SM_Boulder.fbx");
        assert_eq!(boulder.len(), 1);
        let added = &boulder[0];
        assert_eq!(
            (added.slot.as_str(), added.name.as_str(), added.added),
            ("OpenDAMDefault", "OpenDAMDefault", true)
        );
        assert_eq!(
            textures(&images, added),
            [(
                Role::BaseColor,
                paths(&["Dungeon Props/Models/SM_Boulder.png"]),
                Via::Stem
            )]
        );
        // Scans/T_Boulder_D.png matches the model's name, but lies in another pack
    }

    #[test]
    fn the_added_slot_follows_the_kept_slots() {
        let (_, lamp) = infer("Dungeon Props", "Dungeon Props/Models/SM_Lamp.fbx");
        let slots: Vec<(&str, bool)> = lamp.iter().map(|m| (m.slot.as_str(), m.added)).collect();
        assert_eq!(
            slots,
            [("DefaultMaterial", false), ("OpenDAMDefault", true)]
        );
        let (_, shelf) = infer("Dungeon Props", "Dungeon Props/Models/SM_Shelf.fbx");
        let slots: Vec<(&str, bool)> = shelf.iter().map(|m| (m.slot.as_str(), m.added)).collect();
        assert_eq!(
            slots,
            [("OpenDAMDefault", false), ("OpenDAMDefault2", true)]
        );
        let (_, stool) = infer("Dungeon Props", "Dungeon Props/Models/SM_Stool.fbx");
        assert_eq!(
            (stool[0].slot.as_str(), stool[0].name.as_str()),
            ("Material", "Material")
        );
    }

    #[test]
    fn a_unity_material_wins_over_suffixes_and_says_cutout() {
        let (images, log) = infer("Unity Moss", "Unity Moss/Models/SM_Log.fbx");
        let (bark, leaves) = (&log[0], &log[1]);
        // The .fbx.meta remap finds M_LogBark.mat, not T_Bark_D.png beside the model
        assert_eq!(
            textures(&images, bark),
            [
                (
                    Role::BaseColor,
                    paths(&["Unity Moss/Textures/T_Bark_Albedo.png"]),
                    Via::Unity
                ),
                (
                    Role::Normal,
                    paths(&["Unity Moss/Textures/T_Bark_Normal.png"]),
                    Via::Unity
                ),
            ]
        );
        assert_eq!(bark.surface, Surface::Opaque);
        // Leaves.mat is found by the slot's name, clips alpha, and names an image with no suffix
        assert_eq!(
            textures(&images, leaves),
            [(
                Role::BaseColor,
                paths(&["Unity Moss/Textures/T_LeafAtlas.png"]),
                Via::Unity
            )]
        );
        assert_eq!(leaves.surface, Surface::Cutout);
        assert!(!leaves.cutout_suggested, "the material said it");
    }

    #[test]
    fn an_mi_slot_with_no_textured_mat_uses_its_m_twin() {
        let mat = |textures: &[&str]| unity::Material {
            textures: textures
                .iter()
                .map(|p| (p.to_string(), "b0000000000000000000000000000001".into()))
                .collect(),
            alpha_clip: false,
        };
        let pack = UnityPack {
            by_guid: HashMap::from([(
                "a0000000000000000000000000000001".to_string(),
                "Cave/Materials/MI_Blank.mat".to_string(),
            )]),
            materials: BTreeMap::from([
                (
                    "Cave/Materials/M_RockTiles.mat".to_string(),
                    mat(&["_BaseMap"]),
                ),
                ("Cave/Materials/MI_Blank.mat".to_string(), mat(&[])),
                ("Cave/Materials/M_Blank.mat".to_string(), mat(&["_MainTex"])),
                ("Cave/Materials/MI_Own.mat".to_string(), mat(&["_BumpMap"])),
                ("Cave/Materials/M_Own.mat".to_string(), mat(&["_MainTex"])),
                ("Cave/Materials/M_Bare.mat".to_string(), mat(&[])),
            ]),
        };
        let fbx = "Cave/Meshes/SM_LargeWall_6x9.fbx";
        let none = BTreeMap::new();
        let textures = |found: Option<&unity::Material>| {
            found.map(|m| m.textures.keys().cloned().collect::<Vec<_>>())
        };

        // DungeonKit's LargeWall6x9: no MI_RockTiles.mat, so M_RockTiles.mat and its _BaseMap
        assert_eq!(
            textures(pack.material(&none, fbx, "MI_RockTiles")),
            Some(vec!["_BaseMap".to_string()])
        );
        // A remap to a blank MI_ .mat falls back by that .mat's name, whatever the slot's
        let remap = BTreeMap::from([(
            "Stone".to_string(),
            "a0000000000000000000000000000001".to_string(),
        )]);
        assert_eq!(
            textures(pack.material(&remap, fbx, "Stone")),
            Some(vec!["_MainTex".to_string()])
        );
        // An MI_ .mat with textures of its own keeps them
        assert_eq!(
            textures(pack.material(&none, fbx, "mi_own")),
            Some(vec!["_BumpMap".to_string()])
        );
        // A twin with no textures doesn't help, and other names have no twin
        assert_eq!(pack.material(&none, fbx, "MI_Bare"), None);
        assert_eq!(pack.material(&none, fbx, "RockTiles"), None);
    }

    #[test]
    fn alpha_below_half_is_a_cut_and_half_is_not() {
        use image::{ImageBuffer, Rgb, Rgba};
        let dir = tempfile::tempdir().unwrap();
        let save8 = |name: &str, alpha: u8| {
            let mut img = ImageBuffer::from_pixel(2, 2, Rgba([90u8, 90, 90, 255]));
            img.put_pixel(1, 1, Rgba([90, 90, 90, alpha]));
            img.save(dir.path().join(name)).unwrap();
        };
        let save16 = |name: &str, alpha: u16| {
            let mut img = ImageBuffer::from_pixel(2, 2, Rgba([9000u16, 9000, 9000, 65535]));
            img.put_pixel(0, 1, Rgba([9000, 9000, 9000, alpha]));
            img.save(dir.path().join(name)).unwrap();
        };
        save8("a127.png", 127);
        save8("a128.png", 128);
        save8("a254.png", 254);
        save16("w32767.png", 32767);
        save16("w32768.png", 32768);
        ImageBuffer::from_pixel(2, 2, Rgb([90u8, 90, 90]))
            .save(dir.path().join("rgb.png"))
            .unwrap();
        let names = [
            "a127.png",
            "a128.png",
            "a254.png",
            "w32767.png",
            "w32768.png",
            "rgb.png",
        ];
        let mut images = PackImages::new(
            names
                .iter()
                .map(|n| Image {
                    id: n.to_string(),
                    path: n.to_string(),
                })
                .collect(),
        );
        let memo = Memo::default();
        let cut = |images: &mut PackImages, name: &str| {
            let i = images.find(name).unwrap();
            images.has_cut_alpha(&mut Probes::new(dir.path()), i, &memo)
        };
        // 8 bit: 127 is below 0.5, 128 is not
        assert!(cut(&mut images, "a127.png"));
        assert!(!cut(&mut images, "a128.png"));
        assert!(!cut(&mut images, "a254.png"));
        // 16 bit: the same boundary at its own depth
        assert!(cut(&mut images, "w32767.png"));
        assert!(!cut(&mut images, "w32768.png"));
        // No alpha channel, no cut
        assert!(!cut(&mut images, "rgb.png"));
        // Grey with alpha reads its own alpha channel
        let mut la = ImageBuffer::from_pixel(2, 2, image::LumaA([90u8, 255]));
        la.put_pixel(0, 0, image::LumaA([90, 127]));
        la.save(dir.path().join("la127.png")).unwrap();
        assert!(read_cut_alpha(&dir.path().join("la127.png")));
        // A JPG has no alpha channel, so its header answers without a decode
        assert!(!read_cut_alpha(
            &root().join("Dungeon Props/Textures/T_Wall_D.jpg")
        ));
    }

    /// The materials of a model at `fbx_path` in `pack` whose one slot `slot` references
    /// `references`, by type, with its relative path.
    fn infer_slot(
        pack: &str,
        fbx_path: &str,
        slot: &str,
        references: &[(&str, &str)],
    ) -> (PackImages, Vec<Material>) {
        let images = pack_images(pack);
        let facts = FbxFacts {
            slots: vec![Slot {
                name: slot.into(),
                textures: references
                    .iter()
                    .map(|(kind, relative)| {
                        (
                            kind.to_string(),
                            vec![TextureRef {
                                file: None,
                                relative: Some(relative.to_string()),
                            }],
                        )
                    })
                    .collect(),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let unity = pack.starts_with("Unity Moss").then(|| {
            UnityPack::read(
                &pack_files(pack),
                &mut Probes::new(root()),
                &Memo::default(),
            )
        });
        one(images, unity.as_ref(), fbx_path, &facts)
    }

    #[test]
    fn a_domains_materials_dont_depend_on_the_order_its_models_are_read_in() {
        // SM_Leaf's FBX calls T_LeafAtlas, which has no suffix, a normal map; SM_Log's
        // Leaves.mat says it is a base color, and a Unity property wins whichever is read first
        let pack = "Unity Moss";
        let unity = UnityPack::read(
            &pack_files(pack),
            &mut Probes::new(root()),
            &Memo::default(),
        );
        let leaf_facts = FbxFacts {
            slots: vec![Slot {
                name: "Frond".into(),
                textures: BTreeMap::from([(
                    "normal".to_string(),
                    vec![TextureRef {
                        file: None,
                        relative: Some("../Textures/T_LeafAtlas.png".into()),
                    }],
                )]),
            }],
            has_kept_mesh: true,
            ..FbxFacts::default()
        };
        let log_facts = fixture_facts("Unity Moss/Models/SM_Log.fbx");
        let model = |path: &'static str, facts| DomainModel {
            pack: 0,
            library: 0,
            unity: Some(&unity),
            item_path: path,
            fbx_path: path,
            facts,
            asset_name: pascal(stem_of(path)),
            edits: BTreeMap::new(),
        };
        let leaf = model("Unity Moss/Models/SM_Leaf.fbx", &leaf_facts);
        let log = model("Unity Moss/Models/SM_Log.fbx", &log_facts);
        let run = |models: &[&DomainModel<i32>]| {
            let mut catalogs = HashMap::from([(0, pack_images(pack))]);
            let models: Vec<DomainModel<i32>> = models
                .iter()
                .map(|m| DomainModel {
                    unity: m.unity,
                    asset_name: m.asset_name.clone(),
                    edits: m.edits.clone(),
                    ..**m
                })
                .collect();
            domain(
                &mut catalogs,
                &models,
                &mut [&mut Probes::new(root())],
                &Memo::default(),
            )
            .0
        };
        let forward = run(&[&leaf, &log]);
        let mut backward = run(&[&log, &leaf]);
        backward.reverse();
        assert_eq!(forward, backward);

        // The FBX's reference answers the slot with the image's one layout, BaseColor, and the
        // set two models use keeps its stem
        let frond = &forward[0][0];
        assert_eq!(frond.textures.len(), 1);
        let binding = &frond.textures[&Role::BaseColor];
        assert_eq!(
            (
                binding.via,
                binding.asset_name.as_str(),
                binding.files.as_slice()
            ),
            (
                Via::Fbx,
                "LeafAtlas",
                &["Unity Moss/Textures/T_LeafAtlas.png".to_string()][..]
            )
        );
        assert_eq!(
            forward[1][1].textures[&Role::BaseColor].asset_name,
            "LeafAtlas"
        );
    }

    #[test]
    fn an_image_referenced_as_two_types_gives_the_first_types_role_only() {
        // Blender links Emission Color to the base color image: the image is one BaseColor, and
        // no Emission binding is left without a file that gives it
        let (images, screen) = infer_slot(
            "Dungeon Props",
            "Dungeon Props/Models/SM_Screen.fbx",
            "Screen",
            &[
                ("baseColor", "../Textures/mattress_01.png"),
                ("emissive", "../Textures/mattress_01.png"),
            ],
        );
        assert_eq!(
            textures(&images, &screen[0]),
            [(
                Role::BaseColor,
                paths(&["Dungeon Props/Textures/mattress_01.png"]),
                Via::Fbx
            )]
        );
    }

    #[test]
    fn a_slot_takes_every_role_from_its_first_source_with_an_answer() {
        // The FBX names only a base color: it wins over the slot's suffixed T_StoneFloor_D, and
        // the slot takes nothing from a later source, not even T_StoneFloor_N's normal map
        let (images, floor) = infer_slot(
            "Dungeon Props",
            "Dungeon Props/Models/SM_Floor.fbx",
            "StoneFloor",
            &[("baseColor", "../Textures/T_Wall_D.jpg")],
        );
        assert_eq!(
            textures(&images, &floor[0]),
            [(
                Role::BaseColor,
                paths(&["Dungeon Props/Textures/T_Wall_D.jpg"]),
                Via::Fbx
            )]
        );

        // The FBX's reference wins over the Unity material, which then gives no normal map
        let (images, log) = infer_slot(
            "Unity Moss",
            "Unity Moss/Models/SM_Log.fbx",
            "Bark",
            &[("baseColor", "T_Bark_D.png")],
        );
        assert_eq!(
            textures(&images, &log[0]),
            [(
                Role::BaseColor,
                paths(&["Unity Moss/Models/T_Bark_D.png"]),
                Via::Fbx
            )]
        );

        // Without a reference, the slot takes its every role from suffixes
        let (images, floor) = infer_slot(
            "Dungeon Props",
            "Dungeon Props/Models/SM_Floor.fbx",
            "StoneFloor",
            &[],
        );
        assert_eq!(
            textures(&images, &floor[0]),
            [
                (
                    Role::BaseColor,
                    paths(&["Dungeon Props/Textures/T_StoneFloor_D.png"]),
                    Via::Suffix
                ),
                (
                    Role::Normal,
                    paths(&["Dungeon Props/Textures/T_StoneFloor_N.png"]),
                    Via::Suffix
                ),
            ]
        );

        // A suffixed base color wins over SM_Boulder.png, the image with the model's stem
        let (images, boulder) = infer_slot(
            "Dungeon Props",
            "Dungeon Props/Models/SM_Boulder.fbx",
            "Iron",
            &[],
        );
        assert_eq!(
            textures(&images, &boulder[0])[0],
            (
                Role::BaseColor,
                paths(&["Dungeon Props/Textures/T_Iron_D.png"]),
                Via::Suffix
            )
        );
    }

    #[test]
    fn file_reads_are_kept_while_the_file_keeps_its_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("T_Rock_D.png");
        std::fs::write(&file, b"one").unwrap();
        let memo = FileMemo::new();
        let reads = std::cell::Cell::new(0);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            reads.get()
        };
        assert_eq!(memo.get(&file, Stamp::of(&file), read), Some(1));
        assert_eq!(
            memo.get(&file, Stamp::of(&file), read),
            Some(1),
            "unchanged: not read again"
        );
        std::fs::write(&file, b"three").unwrap();
        assert_eq!(
            memo.get(&file, Stamp::of(&file), read),
            Some(2),
            "a new size is read again"
        );
        let handle = std::fs::File::options().write(true).open(&file).unwrap();
        handle
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(
            memo.get(&file, Stamp::of(&file), read),
            Some(3),
            "a new mtime too"
        );
        assert_eq!(
            memo.get(
                &dir.path().join("gone.png"),
                Stamp::of(&dir.path().join("gone.png")),
                read
            ),
            None
        );
        assert_eq!(reads.get(), 3);
    }

    #[test]
    fn inference_reads_files_through_the_memo_it_is_given() {
        let guard = "Dungeon Props/Models/SK_Guard.fbx";
        let facts = fixture_facts(guard);
        let model = DomainModel {
            pack: 0,
            library: 0,
            unity: None,
            item_path: guard,
            fbx_path: guard,
            facts: &facts,
            asset_name: "Guard".into(),
            edits: BTreeMap::new(),
        };
        let read = |memo: &Memo| {
            let mut catalogs = HashMap::from([(0, pack_images("Dungeon Props"))]);
            domain(
                &mut catalogs,
                std::slice::from_ref(&model),
                &mut [&mut Probes::new(root())],
                memo,
            )
            .0
        };
        let (memo, other) = (Memo::default(), Memo::default());
        let first = read(&memo);
        assert!(first[0][0].cutout_suggested);
        let cached = |memo: &Memo| {
            let entries = memo.cut_alpha.entries.lock().unwrap();
            entries
                .keys()
                .map(|k| k.strip_prefix(root()).unwrap().to_path_buf())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cached(&memo),
            [PathBuf::from("Dungeon Props/Textures/T_Guard_D.png")]
        );
        // Another memo starts empty, and a second read through the first gives the same answer
        assert!(cached(&other).is_empty());
        assert_eq!(read(&memo), first);
        // A Unity pack's .meta and .mat files go through it too
        let unity = UnityPack::read(&pack_files("Unity Moss"), &mut Probes::new(root()), &memo);
        assert!(unity
            .materials
            .contains_key("Unity Moss/Materials/Leaves.mat"));
        assert!(!memo.meta_guids.entries.lock().unwrap().is_empty());
        assert_eq!(memo.materials.entries.lock().unwrap().len(), 2);
    }

    #[test]
    fn set_names_follow_their_users() {
        let images = pack_images("Dungeon Props");
        let floor = images.set_of[images
            .find("Dungeon Props/Textures/T_StoneFloor_D.png")
            .unwrap()];
        let names = ["Totem".to_string(), "Pillar".to_string()];
        let one = |_: usize, _: Role| 1;
        // No user, or two: its stem
        assert_eq!(set_name(&images, floor, &[], &names, one), "StoneFloor");
        let both = [
            (0, "Stone".to_string(), vec![Role::BaseColor]),
            (1, "Stone".to_string(), vec![Role::BaseColor]),
        ];
        assert_eq!(set_name(&images, floor, &both, &names, one), "StoneFloor");
        // One user: the model's name, with the material's when it has several sets in the role
        let pillar = [(1, "Stone".to_string(), vec![Role::BaseColor, Role::Normal])];
        assert_eq!(set_name(&images, floor, &pillar, &names, one), "Pillar");
        let crowded = |_: usize, role: Role| if role == Role::Normal { 2 } else { 1 };
        assert_eq!(
            set_name(&images, floor, &pillar, &names, crowded),
            "PillarStone"
        );
    }
}
