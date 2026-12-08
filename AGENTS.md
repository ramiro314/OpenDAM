# OpenDAM

A personal, Linux-only desktop asset manager for game-dev assets (glTF/FBX/OBJ models, PNG sprites
and textures). It is a hard fork of [LawLaw09/OpenDAM](https://github.com/LawLaw09/OpenDAM), an
AEC/archviz DAM: it diverges freely and ports nothing back. Agents dispatched by Mission Control
build and maintain it. The app keeps the name "OpenDAM" and the identifier `com.opendam.desktop`.

Stack: Tauri v2 (Rust backend), React 18 + TypeScript + Vite + Zustand frontend, SQLite (sqlx,
FTS5), and a Python preview worker for formats Rust can't decode.

## Commands

Set up a fresh checkout or worktree with `mise install && make deps`. `mise.toml` pins bun, rust,
uv and cargo-nextest; uv pins Python from `packages/preview-engine/.python-version`.

| Command | What it does |
|---|---|
| `make deps` | `bun install` and `uv sync`, rerun only when a manifest or lockfile changes |
| `make dev` | Runs the app with hot reload (`tauri dev`), under a memory cap (see [Memory-heavy tools](#memory-heavy-tools)) |
| `make lint` | oxlint, oxfmt check, `cargo fmt --check`, clippy (`-D warnings`), ruff format check, ruff check |
| `make check` | Tauri crate/npm version match, `tsc`, `cargo check` |
| `make test` | `bun test` and `cargo nextest run`, both writing JUnit XML (see below), and the preview engine's `pytest` |
| `make build` | Release build without bundling (`tauri build --no-bundle`) |
| `make install` | `make build`, then installs `~/.local/bin/opendam`, a desktop entry, an icon and the preview engine under `~/.local/share/opendam/preview-engine` |
| `make uninstall` | Removes exactly what `make install` created, never the master DB or a library's `.opendam/` |

CI runs `make deps check lint build` and, in a separate job, installs the Blender that
`.github/blender.env` pins (`scripts/install-blender.sh`, sha256-checked and cached) and runs the same bun test, nextest and pytest runs as `make test`, as separate steps so failed TypeScript test files are rerun once to tell flakes from failures (`.github/actions/mission-flake-report`, settings in `.mission/testing.json`). Pull requests that change only Markdown, `docs/`, `.gitignore` or `LICENSE` skip both jobs, which still passes the required check. Both jobs install system packages through `.github/actions/apt-install`, which caches the downloaded `.deb` files. CI's build job turns off LTO and uses 16 codegen units (see the comment in `.github/workflows/ci.yml`), so only a local `make build` or `make install` builds the full release profile. Formatting is enforced: run `bun run format`,
`cargo fmt` (in `apps/desktop/src-tauri`) or `uv run ruff format` (in `packages/preview-engine`)
before committing.

**App version.** Every build (`make dev`, `make build`, `make install`) reads git history for its
version (`build.rs`, `src/version.rs`), so build from a git checkout.
- **A merge on `main`** is `YYYY.MM.DD.N`: its committer date in the merge commit's own timezone,
  and N its place among that day's first-parent commits on `main` (`origin/main`, else `main`).
- **Any other build** is the latest such merge it contains, then `-dev.<short hash>`, then
  `.dirty` when tracked files have uncommitted changes.
- **Overrides and fallback.** A non-blank `OPENDAM_VERSION` overrides the version. Without git
  and without it, the version is `unknown`, with a build warning.
- **Where it shows.** The status bar, Settings' About line (with the full commit) and the
  export manifest's `exporter.version`.
- **CI's shallow checkout** gives an approximate version. CI builds are never installed, so the
  checkout stays shallow.
- **The `0.1.0` is unused.** The `0.1.0` in `Cargo.toml`, `package.json` and `tauri.conf.json`
  is there because Cargo needs a semver value. The app never reads it, so leave it as it is.

To run, inspect or screenshot the app, read [docs/agents/running-the-app.md](docs/agents/running-the-app.md).

## Layout

```
apps/desktop/                 Tauri app (bun workspace @opendam/desktop)
  src/                        React frontend: components/, store/ (Zustand), api/ (IPC wrappers), types/, utils/
  src-tauri/
    src/commands/             Tauri IPC commands (asset, autotag, collection, export, library, preview, settings, shell, tag)
    src/autotag/              AI auto-tagging: settings, keyring credentials, providers, run engine and run tables
    src/export/               Game export to Dungeon Game bundles: contract (schema validation and the
                              importer's other rules), tags (each asset's tags as full paths, sorted
                              by UTF-16 code unit, in the manifest since contract version 2, where a
                              tag the game refuses by its form refuses its asset), settings, the
                              export cache, check_outside_libraries,
                              which refuses an export root equal to, inside or holding a library root,
                              after resolving symlinks, blender.rs, which finds Blender, gates it to
                              BLENDER_SERIES (5.3) and runs normalize.py (embedded, versioned by
                              NORMALIZE_VERSION) as one headless job per model or animation and checks its
                              result, which the Check runs for each one the export cache doesn't hold
                              (cache::model_key, and cache::animation_key, which holds the key of the
                              model the animation follows, so its job runs after that model's),
                              animation, an animation's default avatarFrom (the rigged model sharing
                              the most bone names), its bones-subset rule and the humanoid suggestion,
                              check, the Export view's Check over a domain
                              (names, packs, textures, conversion and hashes, memoized in file_hashes,
                              and FBX models and animations by fbx_facts, which asks the preview
                              worker and caches its answers, with collision::PATTERNS, the one list
                              of collision meshes the export drops, and, from contract version 3,
                              each member texture set as a standalone material with your tile size,
                              refused without one), fingerprint, what a Check
                              read, bundle, which stages the bundle beside the domain's folder,
                              diffs it and swaps it in by renaming (through src/fs_swap.rs), infer, which groups a pack's
                              images into texture sets and infers each model's materials,
                              textures, which converts a set's sources into URP roles (split,
                              merge, green flip, to PNG) as PNG cached by cache::texture_key, unity,
                              which reads a Unity pack's .meta and .mat files, edits, your
                              corrections in export_edits, and game, what the detail panel's Game
                              tab shows, with a model's rig and facing, an animation's avatarFrom
                              and takes, and the GLB of "Show as exported" (exported_view)
    src/import/               Pack import from originals (docs/plans/pack-import/plan.md): unitypackage,
                              the extract_unitypackage step, which unpacks a .unitypackage into a
                              folder tree (every file and .meta, nested packages as folders, or
                              one render pipeline's), gives
                              each file its source path and skips and reports unsafe and duplicate
                              entries, writing only regular files and folders (also from a variant
                              package read straight from a zip, `extract_variant`), zipfile, the
                              extract_zip step, which copies a zip or one folder of it on the
                              same terms, and place, the place
                              phase's flatten, hoist, rename and exclude steps over that tree, which
                              name a file by source path, move or drop its .meta with it, and fail
                              naming the step and path on a clash or a source no longer produced
                              (a hoist whose folder is missing is a no-op, which the scan's preview
                              reports in its tree's `warnings`, or for an Unreal pack's estimated
                              tree as a note in its `notes`, and then its build as a run warning,
                              `SkipReason::NoHoistFolder`; a hoist of a folder an earlier flatten
                              merged into the root isn't missing),
                              scan, an original's candidate packs (Unity cache, Fab variants,
                              Kenney packs, any zip) with presets, default targets and steps and
                              a preview of each build's tree, made by the same extract and place
                              code run over the archive's index (`list_*`, `place_listed`), which
                              reads no file body and writes nothing. A `.unitypackage` whose nested
                              packages name two or more render pipelines, so that choosing leaves
                              one out, offers each, URP ticked, none ticked without one, and the
                              extract step stores the choice as its `pipeline` option, so a
                              Rebuild repeats it: the build keeps loose files and nested packages
                              naming that pipeline, among others or alone, or none
                              (`scan::keeps_package`). `scan::package_pipelines` reads a package's
                              file name, stricter than `scan::pipeline`, which only labels Fab
                              variants: `Standard Assets` names no pipeline. A zip's variant is
                              refused a pipeline,
                              records, the import tables (imports, import_packs, import_steps,
                              import_outputs, import_moves, import_runs) and the step edits and
                              rebuilds they refuse while a run for the pack is queued or running
                              (and a step edit read at an older `recipe_rev`),
                              edits, which records an in-app rename or delete in a pack as
                              its steps and moves its `.meta` with it, drift, the outside
                              changes a Rebuild answers (each file added, changed or missing
                              against the manifest, with only the choices its origin can
                              honour) and the kept files they carry,
                              original, the original's state check and Locate
                              original (`check_library`, `locate`),
                              metadata, the metadata step's `datapackage.json` by preset (Unity,
                              Fab, Kenney, none) and the Kenney store page lookup, build, a pack's build, first or later (stage beside the target,
                              lock, re-check, journal, swap, carry, index with Prune::Defer,
                              commit current_build, settle, or roll back), with test hooks to
                              pause, fail or crash it, carry, which moves rows to their files' new
                              paths and back, recovery, which finishes or undoes a swap a crash or
                              a dropped task left (recover_swaps), remove, Remove import's run
                              (lock, re-check, journal `removing`, delete the manifest's files,
                              prune, drop the records), which recovery finishes, and engine, the durable run
                              queue (one run at a time,
                              owner and heartbeat, import:progress and import:updated, Cancel
                              before the lock), behind commands/import.rs, and unity_glb, the
                              convert phase: one textured X.glb per model stem (FBX over OBJ,
                              none where the folder ships one), made by the embedded
                              unity_glb.py (versioned by UNITY_GLB_VERSION) in Blender on a work
                              copy, whose binary .mat, .prefab and .unity files the preview
                              worker's unity_binary_to_text rewrites as text, under the memory
                              cap in settings (import.blenderMemoryMax), and cached in
                              ~/.cache/opendam/import/glb by a key over every input's source
                              path, final name and sha256 (and, with binary Unity files,
                              unity_text.py's VERSION and the locked UnityPy). A material's maps
                              come from its raw property names, then the display names in its
                              `.shadergraph` (an input), and a base color with neither from its only
                              texture, tinted by the material's color (a base found by name keeps a
                              white factor), a blank `MI_X` slot uses `M_X`, and a mask applies with
                              no base color too. A material with no cutout keyword is still a cutout
                              on its base's alpha when its `.shader` or `.shadergraph` (both inputs)
                              always clips on that alpha (`clipped_on`). Unity's sRGB colors are
                              written linear, but for HDR ones, and a prefab's material list skips a
                              slot no face uses and orders the rest by their first face, as Unity's
                              submeshes do. Each mesh keeps its own lowest `_LOD<n>`, a
                              `*_Billboard` mesh is dropped beside any other mesh the file keeps,
                              and every placed GLB, new or cached, is read so one with no mesh and
                              no animation warns on every run (`SkipReason::NoMesh`), unless its
                              model is named as a collider.
                              A version bump changes every GLB's key, so a Rebuild reconverts
                              the pack, and nothing flags a pack built by an older version;
                              and unreal_glb, the
                              export_unreal step: a zip's content-only Unreal project (refused
                              with a Source/ folder) unzipped to a work copy with its plugins
                              enabled there only, exported to GLBs by the embedded
                              unreal_glb.py (UNREAL_GLB_VERSION) in headless Unreal Editor
                              sessions of `batch` assets under import.unrealMemoryMax, the editor
                              found at import.unrealEditorRoot, each GLB cached as its session
                              ends so an interrupted run resumes. It exports the asset registry's
                              meshes and animations and the packages on disk below `Content/`
                              the registry misses whose own class is one, loaded by path (a
                              redirector needs none), and warns on any left without a GLB that
                              didn't fail (`SkipReason::NoGlb`); and tools, what Settings'
                              Import tools section checks (assimp at import.assimpPath, the
                              Unreal Editor) and the conversion cache's size, which Clear
                              empties only while no run executes (Engine::cache_use)
    build.rs                  Stamps the app version and commit from git (OPENDAM_VERSION,
                              OPENDAM_COMMIT), rerun when HEAD's reflog or the sources change
    src/version.rs            The version's pure rules (YYYY.MM.DD.N, -dev, .dirty, the override
                              and the unknown fallback), included by build.rs and tested in the crate
    src/capped.rs             capped_command: a child process in a systemd user scope with
                              MemoryMax (as scripts/memory-cap.sh), uncapped with a warning
                              without systemd-run --user, and exit 137 reported as killed by the cap
    src/fs_swap.rs            Staging a folder beside the one it replaces and swapping it in by
                              rename, shared by the export's bundles and the import's builds
    tests/fixtures/pack-import/  Its fixture originals, made by make_fixtures.py (stdlib only) and
                              committed with its output, and expected/, goldens from the owner's
                              scripts (the extraction's, flatten and hoist Art's after it, and the
                              Unity, Fab and Kenney datapackage.json files gen_datapackage.py and
                              gen_kenney_datapackage.py write), each named with its sha256 in
                              expected/README.md
    tests/fixtures/unity-glb/  The Unity GLB converter's fixture packs, one folder per case, made by
                              make_fixtures.py (stdlib only) and committed with its output
    tests/fixtures/game-export/  The export's fixture library, made by make_fixtures.py under Blender and
                              committed with its output, and fbx_facts.json, its FBX files' facts,
                              which test_fbx_facts.py checks and the Check's tests read
    src/db.rs                 Master DB + per-library SQLite pools and pragmas
    src/watcher.rs            Directory indexing and change detection
    src/preview.rs            Rust raster thumbnails + the persistent Python worker bridge
    migrations/               Library DB schema
    contract/                 Pinned copy of dungeon-game's asset contract schema, never edited by hand:
                              SOURCE.md pins it, scripts/sync-asset-contract.sh re-copies it
packages/preview-engine/      Python worker (worker.py, fbx_nodes.py: an FBX node-tree reader, unity_text.py: binary
                              Unity files as text through UnityPy), uv project, dev venv in .venv/
docs/adr, docs/specs          Upstream design records, kept as history
docs/plans                    Plans for this fork
.github/                      CI workflow, Dependabot, Tauri version check script
```

## Architecture invariants

- **Relative paths in library DBs.** Every path stored in `.opendam/library.sqlite` is relative to
  the library root (`textures/rock.png`, `.opendam/thumbs/...`), so a library folder works wherever
  it is mounted. The one exception is `imports.original_path`: an import's original lives outside
  every library, so it is stored by absolute path, with its size, mtime and sha256. Its state
  (`imports.original_state`, `import::original`) is checked at startup, when a library opens, when
  the Imports view opens and before a Rebuild, by size and mtime, hashing the file only when
  either changed (and a changed file it already hashed, kept in `seen_*`, not again). A missing or
  changed original refuses Rebuild while its packs keep working, until Locate original re-points
  the import at a file with the same sha256, or Use this file names another file's sha256.
- **Originals are read-only.** Nothing writes to an import's original or to the folder it sits in.
  An original inside the library is refused (`import::engine::start_import`). An Unreal
  project is changed (its plugins enabled) only in its work copy under
  `~/.cache/opendam/import/work`.
- **An imported pack changes on disk only by a swap.** A build, first or a rebuild, stages the
  whole pack beside its target as `.<Pack>.import-<build id>` (a dot folder, which no index
  walks), writing its manifest rows under the new build id, then takes the library's `index_lock`
  and the advisory lock and holds both to the end. Under them it re-checks the recipe, the pack
  folder against the current manifest and the staging folder, journals
  `import_packs.swap_state`, moves the live folder aside as `.<Pack>.prev-<build id>` (unless
  the folder is gone, deleted outside OpenDAM and restored at drift: `swap_prev` false), renames
  the staging folder in, carries moved rows, indexes the pack with `Prune::Defer`, and commits by
  flipping `import_packs.current_build` in one transaction. A failure before the commit rolls the
  swap back in-run, and `current_build` stays as it was. Cancel works only before the lock; after
  it a run finishes. Step edits (`records::set_steps`, which bumps `recipe_rev`) and Rebuild are
  refused while a run for the pack is queued or running. A step edit given the `recipe_rev` its
  steps were read at (the Preparation editor's) is also refused once `recipe_rev` moved on, so
  an in-app rename's or delete's step is never overwritten (`Refused::Stale`). A staged file the previous build had,
  by file key, size and sha256, gets that build's mtime, so the index sees it unchanged, moved or
  not, and queues no preview.
- **In-app edits inside a pack become steps.** `rename_asset`, `delete_asset` and `delete_assets`
  are, with Remove import (below), the one other way a built pack changes on disk
  (`import::edits`). Refused while a run for
  the pack is queued or running, they rename or trash each file's `.meta` (one in the current
  manifest) right after it, put it back with the rest when a rename fails, and in the
  transaction that moves or deletes the asset rows, bump `recipe_rev`, move or drop each file's
  manifest row, and append a `rename` or `exclude` by source path for each file that has one,
  except a generated file (its model's step covers it) and a `.meta` (its file's step covers
  it). The pack's `datapackage.json` can't be renamed, and a delete turns the metadata step off.
- **Rows follow their files.** A rebuild carries each moved file's asset row to the file's new
  path (`import::carry`), matched by its file key (`source_path` and whether it is generated),
  keeping its id, metadata and `modified_at`. It runs in two passes, so the order of the moves
  never matters, not even for a swap of two names: every moving row goes aside to
  `<pack>/.opendam-carry/<asset id>`, journaled as `moved` in `import_moves` in the same
  transaction, then each is placed. A row at any path of the new build that the previous build's
  same file didn't hold (a carried file's new path, or that of a file new to this build) belongs
  to a file the new build doesn't have there: unless it is moving itself, it is moved aside too
  and stays there, so the settle prunes it and a rollback puts it back, and no file takes over
  another file's row. A kept file added outside OpenDAM (no source path) is copied from its own
  path, so it is never carried and the row there, its own, never moved aside. The index's
  inserted rows are journaled as `inserted`. A rollback deletes the inserted rows, then reverses
  the moves by asset id in the same two passes, so neither a rebuild nor its rollback loses
  metadata.
- **Outside changes are answered before a Rebuild.** `import::drift` compares the pack folder
  with the current manifest (size and mtime, hashing on a mismatch) and offers each difference
  only the choices its file's origin can honour (`drift::offered`).
  - **The choices travel with the run.** `rebuild_import_pack` refuses choices that don't answer
    the folder now (`drift::STALE`). In the transaction that queues the run it records the
    choices that edit the recipe: an `exclude` for "Leave it out", the metadata step off, and,
    for a Restore, the turning back of an edit that the pack's latest run that never committed
    recorded (`records::uncommitted`). A Restore that would turn back a step you set yourself
    is refused instead. The other choices are stored in `import_runs.drift`, and the build
    checks, before it stages and again under the lock, that the folder still differs exactly
    so.
  - **Clashes.** A file the build would keep (a kept one, or a changed one that keep yours
    would carry) is listed as a `clash`, offering only Discard, when the recipe now writes over
    it (`datapackage.json`, a converted GLB) or its own `exclude` leaves it out.
  - **A `.meta` and its asset.** When an `exclude` leaves out the asset of a kept or changed
    `.meta`, the outcome depends on the asset:
    - **The asset is still in the folder:** the `.meta` is a `clash`, offering only Discard.
    - **The asset is missing:** the `.meta` follows the asset's answer in the same Rebuild. If
      the asset is left out, the `.meta` goes with it and is never kept. The build judges this
      with the Rebuild's own edits made (`drift::kept`).
  - **A deleted pack folder.** When the whole folder is gone, every missing file defaults to
    Restore.
  - **Kept files.** A kept file (`origin = 'kept'`) is carried by every later rebuild. One that
    replaced a recipe file keeps its source path, takes its bytes right after the extraction,
    and goes where the steps put it. One added outside OpenDAM keeps its path, with a `NULL`
    source path (`records::Output::stored_source`).
- **Pruning waits for the commit.** `Prune::Defer` deletes no row, runs no structure pass, and
  journals each row it inserts. Only an import build uses it, between its swap and its commit, so
  the rows of paths only the previous build had are pruned only by the settle's `Prune::Now`,
  after the commit. Every other index run prunes as before.
- **A rollback clears its journal before its folder.** It moves the failed build aside as
  `.<Pack>.failed-<build id>`, puts `.prev-<build id>` back, deletes the inserted rows, reverses
  the moves, and reindexes the restored pack (or, with no previous folder, runs only the
  structure pass). Then `swap_state` and the failed build's records (`import_outputs` and
  `import_moves`) go in one transaction, and only then is `.failed-*` deleted. A rollback step
  that fails leaves the journal set, for recovery.
- **No pruning index reaches a pack mid-swap.** A build holds both the library's `index_lock` and
  its advisory lock from its lock step to the end of its settle or rollback, and sets and clears
  `swap_state` only inside that window, so a caller holding both locks that finds a pack
  `swapping` knows its build is gone, on any machine. `import::recover_swaps` then puts the pack
  back by what is on disk (the plan's first table): it deletes an uncommitted staging folder,
  renames `.prev-<build id>` back, or finishes the rollback, and never rolls a build forward. It
  runs, holding both locks, when a library opens (`db::open_library_db`, before the library is
  registered and before its structure pass) and at the start of `watcher::index_paths` and
  `structure::rebuild_library`, and a caller that can't take both skips it. Only a library open
  also clears the leftovers of packs whose `swap_state` is `NULL` (a staging folder and its rows,
  a `.failed-*` folder, and a `.prev-*` one, which it settles), skipping every pack with a live
  run, judged by its owner and heartbeat (`engine::owner_gone`), not by its status alone, so no
  refresh or startup deletes a live build's staging folder. Recovery indexes only a pack folder
  that exists, never prunes after a rollback with no previous folder (`swap_prev` false), and
  changes nothing on disk for a state no step leaves: it marks the pack `failed` and leaves
  `swap_state` set, which refuses its runs and step edits. A pack recovery leaves journaled, that
  way or because a step of it failed, is spared by the `index_paths` run that follows
  (`Prune::Sparing`, see "Locked variants"), and the next recovery tries again. A `removing`
  pack is finished, never undone (below).
- **A Remove is journaled and always finished.** Remove import queues a `remove` run with the
  pack folder's outside changes as its confirmation showed them (`import::remove`). Holding both
  locks, it re-checks that the folder still differs exactly so, then journals `swap_state =
  'removing'`, deletes exactly the current manifest's files (a file already gone is no error, and
  none through a link) and the folders they leave empty up to the pack folder, and the build
  folders beside it, prunes the pack folder's rows with `Prune::Now`, and last, in one
  transaction, deletes the pack's records and its import's row once no pack is left
  (`records::delete_pack`). Files added outside OpenDAM stay. Recovery finds a `removing` pack
  where it finds a `swapping` one and runs those steps again, with no re-check, from the records
  the Remove kept. A missing or changed original doesn't refuse a Remove.
- **Pack targets never nest.** No pack's target is an ancestor or a descendant of another's, on
  whole path components (`Pub/Pack` holds `Pub/Pack/Sub` but not `Pub/Package`), so every build,
  swap and Remove touches only its own pack's files. The scan, the import
  (`import::engine::start_import`) and a target edit (`set_target`) refuse such a target naming
  the other pack, and one that already exists in the library, and the insert or update itself
  checks the nesting again in the same statement (`records::create_import`,
  `records::set_target`). `check_import_target` answers the same check ahead of time: for a new
  pack, or, given a pack id, for that pack's new target, against every other pack's (the
  pack's own target is free). A built pack's target doesn't move yet.
- **`DELETE` journaling on library DBs.** Library DBs use rollback journaling because WAL's `-shm`
  locking is unreliable on network shares. Keep `SqliteJournalMode::Delete` in `db.rs`.
- **Batched writes.** Database writes go in transactions of about 200 rows, as `watcher.rs` does.
- **Rust-native raster decoding.** Standard rasters (jpg, png, tga, tif, bmp, webp) and Radiance
  `.hdr` are decoded in Rust with the `image` crate. A `.hdr` thumbnail is tone mapped as the
  worker's `.exr` one is. Only formats Rust can't decode go to Python.
- **No upscaled thumbnails.** `generate_image_thumb` reads a raster's size from its header first.
  Sources 512 px or smaller that the webview can display (png, jpg, jpeg, webp, bmp, gif) get no
  thumbnail, and the UI shows the original, chosen by extension (`utils/media.ts`). Smaller TGA,
  TIFF and HDR get a PNG at their own size. A changed raster gets a fresh preview job (as does any
  changed file that takes a preview, see "A changed model gets a fresh preview"), and a job that
  clears or renames a thumbnail deletes the old `_thumb` file before it updates the row. Libraries
  made before this rule lose their upscaled thumbnails once, in the background, through
  `thumb_cleanup.rs`, which records `thumbs_no_upscale` in the library's `library_meta` table.
- **A raster past the decoder's limit stays without a preview.** `generate_image_thumb` reads
  the size from the header, and the decoder refuses a raster past its memory limit before it
  reads a pixel (`ImageError::Limits`). `preview::refuse_job` then ends the job, with no Python
  fallback: it clears any thumbnail and stores the reason in `assets.preview_reason`
  (`db::add_preview_columns`), never in `metadata`. The asset goes to `error`, because the
  structure pass requeues every `none`, so nothing retries until the file changes or you ask
  again. Any finished job clears the reason. The UI shows the reason and never loads an original
  that has one (`imageOf`, `tileMedia`). A worker result with `ok: false` and a `reason` ends
  through `refuse_job` the same way: an FBX 7 whose node tree holds no mesh ("Animation, no mesh"
  or "No mesh", `worker.fbx_without_mesh`) and an `.ai` pdfium can't open. Any other failure
  stays a bare `error`, which the UI offers to retry.
- **One persistent Python worker.** The worker is a long-lived JSON-over-stdio daemon. Send it
  requests over the existing stream; one process serves every file. The queue starts it eagerly
  and asks each new process its `engine_info`, publishing the answer in
  `AppState::engine_version` (`preview::PreviewEngine`). Replies are matched to requests by `id`.
  Other parts of the app, such as the game export's `fbx_facts` and the import's
  `unity_binary_to_text`, send a `preview::WorkerRequest` to the queue, which serves it on that
  process between jobs.
- **Zero telemetry.** The app makes no network calls to analytics or tracking services. The only
  outbound calls are:
  - AI tagging requests to the provider you configured (the Anthropic API, your local `claude`
    CLI, or TypeSafe's Jev). They are made only for runs you start, and nothing is sent until a
    provider is set up.
  - The Kenney store page lookup: one or two HEAD requests to `https://kenney.nl/assets/<slug>`
    per pack, made only by a Kenney pack's build with "Look up store page" ticked, which a
    Kenney import is unless it turns it off (`lookupStorePage: false`, plan D22;
    `import::metadata`). An answer (the page, or a 404 or 410 for each URL) is kept in
    `import_packs.store_page` with the URLs it was for, so a rebuild sends none until you
    clear it or the title or folder its slugs come from changes. No answer, or another status,
    keeps nothing, and the next build asks again.
- **Claude-plan access is personal use only.** Anthropic's "Claude plan" access runs the owner's
  own installed, logged-in `claude` CLI (`autotag/claude_cli.rs`). Anthropic doesn't let
  third-party products offer claude.ai login or plan limits, so this access mode must be removed
  or disabled before the app is ever distributed. Its child process starts from an empty
  environment holding only `claude_cli::CHILD_ENV`, so no API key or other auth override set for
  the app reaches it. Keep it that way.
- **Deterministic search order.** Every search `ORDER BY` in `commands/asset.rs` ends with
  `a.rowid` in the sort direction, and the name sort is `COLLATE NOCASE`, so offset pages never
  overlap or skip, even across assets that share a sort key. Across libraries, ties break by the
  library's position in `get_all_libraries` order, then `rowid`, and the merge compares keys
  exactly as SQLite does (`sort_column` names each field's `SortKind`; NOCASE folds only ASCII).
- **Windowed results.** The grid and the list render only the visible rows plus overscan, from
  `useAssetStore`'s page cache: 200-asset pages by index, at most 25 kept, with selected and
  focused assets pinned. Nothing maps over all results. Change a cached asset through
  `patchCached`, and refetch after anything that shifts indices (`refresh`).
- **A selection doesn't depend on loaded pages.** Shift ranges, Select all (Ctrl+A) and keyboard
  moves to unloaded rows read ids from `search_asset_ids`, in the order of `search_assets`' pages
  (`store/selection.ts`). The Shift anchor, the focused asset's index and the sequence that drops
  stale answers live in `useUIStore` beside `selectedAssetIds`, so each writer there (such as
  `clearSelection`) resets them in the same write; `search` decides what a new query does to them. Actions on the selection go by id to the backend (`delete_assets`,
  `toggle_favorite`, `asset_paths` when any path isn't loaded), never only to the cached assets.
  The detail panel's selection panel (two or more selected, `SelectionPanel.tsx`, its edits in
  `store/selectionPanel.ts`, rules in `utils/selectionEdits.ts`) reads `selection_summary` and writes through `set_assets_tag`,
  `update_assets` (rating and label), `toggle_favorite` and the collection commands the same way,
  then patches the cached ones. Each edit works out what to write from the summary read for its
  own selection (`summaryOf`), and does nothing while that summary loads. A metadata write
  outside it (F, a card's heart, an auto-tag run) moves `useAssetStore.metadataRevision`, and the
  panel reads its selection's summary again. A
  backend read by index (a Shift range, Select all, a move to an unloaded row) counts only when
  it agrees with the grid (`checkedIds`): it begins and ends with the ids the grid knows at its
  ends, and the results end where the grid's total says. Else the results refresh and it is
  asked once more, then dropped, never shifted. A search that
  selects other assets (folder, search text, filters) clears the selection, so no action reaches
  assets the results no longer show; a re-sort keeps it.
- **No `backdrop-filter` in the grid or the list.** Under GPU rendering (`gpu-shm` on NVIDIA) each
  one is a compositing layer, and once the grid scrolls WebKitGTK 2.54's compositor re-renders
  them without end, growing the web process about 500 MB/s. `gridStyles.test.ts` keeps them out
  of `components/AssetGrid/*.css`, and the scroll bench's M1 check measures the web process held
  still deep in the grid.
- **Master DB is the tag and collection catalog.** Tag and collection lists are read from master.
  Definition create, update and delete write to master, then mirror to every open library DB.
  `asset_tags` and `collection_assets` rows go only to the asset's own library
  (`Database::library_of_asset`). There is no "active library": every caller names a library or
  iterates all of them (`get_all_libraries`, in library-id order). When libraries open
  (`Database::sync_open_libraries`), master first gains the definitions it lacks from every open
  library (insert-only), then every mirror is overwritten from master and drops memberships for
  assets its library doesn't hold. Mirror writes update rows in place (`db::upsert_tag`,
  `db::upsert_collection`), never `REPLACE`, which cascade-deletes memberships and child
  collections.

- **An index reads and prunes only what it walks.** Every index run (`watcher::index_pool`) loads,
  and may delete, only the asset rows at or under the paths it walks, compared on whole path
  components (`Pub/Pack` holds `Pub/Pack/Rock.fbx` but not `Pub/Package/Rock.fbx`). A run over
  the library root covers every row, as it always has.
- **Locked variants.** `watcher::index_paths_locked` and `structure::rebuild_library_locked` take
  the held `index_lock` guard and the held advisory `watcher::IndexLock` guard as proof and never
  lock again. Code that holds the locks calls these, never `index_paths` or `rebuild_library`
  (`index_lock` isn't re-entrant). `index_paths` takes both locks, runs swap recovery, and calls
  `index_paths_locked` with `Prune::Now`, or with `Prune::Sparing` over the targets of packs still
  journaled after it. `rebuild_library` takes `index_lock`, then the advisory lock, waiting up to
  5 s for it (`IndexLock::acquire_within`). Under both sit lock-free cores,
  `watcher::index_pool` and `structure::rebuild`, for a pool that isn't registered yet. An index
  run takes a `watcher::Prune`: `Now` deletes the rows of files it didn't find and ends with the
  structure pass; `Sparing` does the same except that it walks, writes and prunes nothing at or
  under its folders; and `Defer` deletes no row, runs no pass, and reports each row it inserts to
  an `InsertJournal` inside the inserting transaction. A pack import build runs `Defer`,
  `index_paths` runs `Now` or `Sparing`, and every other run is `Now`.
- **The advisory lock keeps itself fresh.** `watcher::IndexLock` writes a token naming its holder
  (a keyed hash of the machine id, boot id and pid namespace, then pid, process start time and a
  nonce), re-reads it after 100 ms, and rewrites its timestamp every 30 s while held. A lock is
  stale once its mtime is 120 s old, or at once when its token names a gone process in this
  machine, boot and pid namespace. A guard deletes the file on drop only while the file holds its
  token. `index_pool` re-reads the token (its `advisory` argument) right before it prunes, and
  prunes nothing once the lock is lost. Every holder lets go through `IndexLock::release`, which
  first runs the structure pass when `structure_pending` is set and the file still holds its
  token.
- **No structure pass without both locks.** Every pass runs holding the library's `index_lock`
  and its advisory lock, so none runs between a pack import's swap and its commit on any machine.
  The pass at library open runs in `db::open_library_db`, after `connect_library_sqlite` (which
  runs none) and before the library is registered. `import::recover_swaps` is where swap recovery
  runs, holding both locks: at open, and at the start of `index_paths` and `rebuild_library`.
- **A command's structure pass can be late, never lost.** `delete_asset`, `delete_assets`,
  `rename_asset` and `set_pack_override` call `rebuild_library` before they return. When another
  holder keeps the advisory lock past its 5 s wait, it sets `structure_pending` in
  `library_meta`, returns, and leaves the library's one follow-up task (`Database::follow_ups`),
  which runs the pass once both locks free if it is still pending and announces it on
  `Database::late_passes`, which the app turns into `library:updated`. A library open that finds
  the lock held sets the flag too. The holder's release, the follow-up task, or the next open or
  index run, whichever comes first, runs it. Each pass clears the flag as it starts, so a flag set
  during a pass is caught at the release, and sets it again when it fails, to `failed`, which the
  failing holder's own release leaves to the next entry point (`structure::owed_to_release`).
  Known gap: until then
  `group_id`, `folders` and support roles lag the indexed paths, a few seconds behind another
  machine's refresh and as long as a build's swap behind a build, and a machine running an older
  OpenDAM never runs a pending pass.

- **Structure is derived.** `folders` (each folder's path, parent, name, `is_pack`, and its
  recursive `item_count`, `hidden_count` and `split_groups`, the root being `path = ''`, and a
  pack's name, cover, gallery, license, `datapackage.json` and files by kind in `pack_json`) and
  `assets.support_role`, `assets.group_id` and `assets.bundled_preview` are recomputed by
  `structure.rs` from the indexed paths and sizes: `structure::derive` is a pure function, and
  the pass writes only the rows that changed, in 200-row transactions. The pass reads a pack's
  license file (`structure::parse_license`) only when the file's size or mtime changed since it
  last read it, or an older `LICENSE_PARSER` read it, and a pack's `datapackage.json`
  (`structure::parse_package`, at most 1 MiB) on the same terms under `PACKAGE_PARSER`, and a
  render's header only when it has no read recorded or its size or mtime changed since, so a
  rerun reads no file. A `datapackage.json` (any ASCII case, `structure::is_package_file`) is the
  only JSON file the watcher indexes: a Document whose folder is a pack, as if marked, unless
  it is "Not a pack". A malformed one is ignored with its read recorded, and one it can't read
  records none. It caches a
  render's size on the render's own row: `render_width` and `render_height`, with the
  `size_bytes` and `modified_at` it read them at in `render_read_bytes` and `render_read_mtime`.
  A header it can't read sets all four to `NULL`, so the next pass reads it again. Opening a
  library (`db::open_library_db`) runs the pass once, and every `watcher::index_paths` run ends
  with it, under both of the library's locks. Only
  `structure.rs` writes `folders`, `support_role`, `group_id`, `bundled_preview` and the
  `render_*` columns: a command
  that changes the
  indexed paths (`delete_asset`, `delete_assets`, `rename_asset`) calls
  `structure::rebuild_library` before it returns, rather than patching rows, and that waits for
  any index run holding the locks. Searches hide support files (`support_role IS NOT NULL`) unless
  the filter's `showHidden` is set.
  - An imported pack's Unity material, a `.mat` whose `.mat.meta` is in the manifest of its
    pack's `current_build`, and of no other build, is a `unity` support file. The pass reads
    that set in one query (`structure::read_unity_materials`), as it reads `pack_overrides`, and
    `derive` reads no file for it. A `.mat` outside imported packs keeps its kind and stays
    visible.
  - Your pack edits ("Mark as pack", "Not a pack", a pack's name, license, source URL and cover,
    and the game export's origin and normal-map convention) live only in `pack_overrides`, keyed by the folder's relative path, so they outlive the
    folder going away and coming back. The pass reads them (`structure::read_overrides`) and
    never writes or deletes them. `set_pack_override` writes one, then calls
    `structure::rebuild_library` before it emits `library:updated`, like the commands above.
    Each field falls back on its own, and your edits win: a pack's name is yours, else the
    `datapackage.json` `title`, else the license header's, else the folder's; its cover is yours,
    else the file's `image`, else its first `Preview*` image, else its first `Sample*` image, else
    its largest model, else its first image, else its first visible file; its license is yours,
    else the file's, else the license file's; and its source URL is yours, else the file's. The
    largest model is the biggest grid item that is a model, by its own size, ties by path, from
    the sizes `derive` already has, so it reads no file. It shows as the item's grid tile does: its
    render, its thumbnail, or a stand-in member's. A finished preview updates its card without a
    refetch, and a member's reloads the packs, so `item_thumbnail` alone picks the stand-in. Known
    gap: a lone `.blend` with no render, or a model whose preview failed, wins and shows an icon,
    because `derive` can't see either. Version and
    authors come from the file, else the license header, and the publisher only from the file
    (`pack_holding`). The file's license is its first entry with a `name`, an http(s) URL, or a
    `path` that is an indexed `txt`, `md` or `pdf` file in the pack (`PackageFile::license`).
    "Open license" opens that file, else the pack's license file; a license URL opens with
    "Open", and no URL is fetched until you click.
- **One grid item per group.** A format group (one model in several formats, or a file's copies
  under format folders, plan C11) holds its main item's id in `group_id` on every member, the
  main item included; a file on its own has `NULL`. The main item is chosen GLB > glTF > FBX >
  Blend > OBJ > others, ties by path ignoring case.
  - A model's levels are one group too, in every library: models whose stems match less a final
    `_LOD<n>`, in any case (`structure::split_lod`), in the same folder once format folders are
    taken out. A name with no separator (`RockLOD1`) stays apart, and so does a level on its
    own. The level comes before the format: the main item has no suffix, else `_LOD0`, else the
    lowest level (`structure::member_rank`). A render matches by the same stem, and a model
    exports from an FBX at its main item's level (`export::check::exported_fbx_of`), no suffix
    being level 0, so only the main item exports.
  - A 2D stack (plan C13) is a group too: a sprite's scale and format copies (`Default/`,
    `Double/`, `Vector/`, the table in `structure.rs`), among images in no format group and no
    support files. Style and color folders (`Dark`, `Blue`) aren't in the table, so their
    sprites stay apart. Its main item is a PNG first, then the default scale, then by path.
  - The grid shows main items and files on their own, never other members, even with
    `showHidden`, and support files only with it (`MAIN_OR_SINGLE` and `NOT_SUPPORT` in
    `commands/asset.rs`). The partial index `idx_assets_items` repeats those two terms in its
    `WHERE`, so keep them term for term alike. `preview::claim_jobs` uses `MAIN_OR_SINGLE` itself.
  - File-level filters (search text, kind, extension, folder, name prefix and suffix) match a
    group when one of its files meets all of them together; metadata filters and sort keys read
    the main item. A folder whose `split_groups` is 0 holds every group it has a file of together
    with its main item, so a search for it reads the item's own path, which keeps it as fast as a
    flat search.
  - A folder's `item_count` counts a group once under each folder holding one of its files, so
    it equals the grid's total for that folder. The live counts shown while search text or a
    filter is on (`get_folder_counts`, `get_facet_counts`) follow the same rule: a group counts
    once toward each folder, kind and extension among its files that meet every file-level
    filter, so each count equals the grid's total once you select that folder or value. A format
    pill adds its extension to the active ones, so with extensions active, its count also holds
    the items they match (`FacetCounts::extension_base`).
  - Metadata (rating, color label, favorite, description, tags, collections, and the game
    export's edits in `export_edits`) is the same on every member. Each write expands its asset id through `structure::group_members` in its own
    transaction, which `no_metadata_write_bypasses_group_members` checks, and auto-tag sends
    only main items. A library or folder run sends the grid's items below it, never support
    files: `asset::folder_item_ids` runs the grid's own search for the folder. The bulk folder
    writes (`tag_folder`, `collect_folder` in `commands/folder.rs`) expand a folder through
    `folder_members` instead, which the check also accepts: under the library's index lock, they
    commit about 200 files per transaction, cut only between groups (`group_batches`), and
    re-read the tag or collection for each batch under `Database::catalog_lock`, which every
    definition update and delete also takes. When a group forms or grows, the structure pass
    gives every member the union of the group's tags and collections and the main item's fields
    and export edits (`apply_unions`). An image's export `assetName` also reaches every source
    of its texture set (`export::edits::write`).
  - Delete and rename reach every member and every render of the item, its bundled preview
    included, unless another item has the same render (`item_files` in `commands/asset.rs`). An
    item records one render, so its others are found by name and the render rule
    (`structure::renders`). A rename gives them all the new stem, each render and, in a group
    with levels, each member keeping its own `_LOD<n>`, refuses before anything moves when a name
    is taken, and puts files back if a step fails.
  - The preview queue skips members other than the main item, and their thumbnails stay on disk.
    An index run queues no new file itself: the pass it ends with queues every file but those
    members (support files' cover images included), so a member is never queued, even during a
    library's first index. The pass also takes a file that has become a member off the queue,
    and `claim_jobs` skips members. One exception: a group whose main item takes no preview,
    such as a `.blend`, keeps its best previewable member queued as a stand-in
    (`structure::preview_stand_ins`, `preview::claim_jobs`'s `stands_in`), and its card shows
    that member's thumbnail. `preview.rs` owns the job
    states and how an asset goes on or off the queue (`preview::enqueue`, `preview::unqueue`).
- **Bundled previews.** An image in a folder named `Previews`, `Preview` or `Renders` (any case)
  renders each model below that folder's parent with the same stem, ignoring case (plan C12).
  The pass makes it a `model_preview` support file and stores its path in `bundled_preview` on
  the model's main item, or on the model when it is on its own. A render **fits** a card when
  both of its cached sides are at least `preview::THUMB_SIZE` (512 px). One of unknown size,
  never read or unreadable, doesn't (`structure::fits`). An item rendered more than once names
  its first render by path that fits, else its first by path, and a render too small to fit
  stays a hidden `model_preview` that moves with its model (plan small-bundled-previews C1-C3).
  An image that renders no model,
  or that the webview can't display itself (`preview::is_webview_displayable`), stays an
  ordinary image, so a render without a thumbnail still shows. `ASSET_COLUMNS` sends an item's
  render as `bundledPreview` when the item is pictured (below), else as `fallbackRender`, each as
  the render's own thumbnail when it has one, else the render itself. Cards and list rows show
  the bundled preview first, then the thumbnail, then the fallback render, then the original,
  then an icon, and move to the next when one fails to load (`tileMedia`), so a model whose
  render is too small shows that render only until it has its own thumbnail. The detail panel
  and the pack gallery show neither for an asset, but a pack whose cover is a model shows its render
  the same way on its card, its tree node and its panel (`commands::folder::Cover`). `preview:done` carries the
  finished file's `filePath` and its `previousThumbnailPath`, so cached models showing either as
  their bundled preview or fallback render switch to its new thumbnail, or to the render itself
  when the thumbnail was cleared (`updateAssetPreview`). An item is **pictured** when its bundled
  preview fits. The
  pass keeps a pictured item off the preview queue and gives its group no stand-in, and
  `claim_jobs` skips its jobs. An item whose render is too small, or that loses its render,
  goes back on the queue unless it already has a preview, and a group whose main item takes no
  preview gets its stand-in. The Rust side is `structure::Structure::pictured`, and every SQL
  check is the one fragment `commands::asset::pictured`.
- **Textured model previews.** FBX and 3DS previews carry their base color textures, found by
  `packages/preview-engine/textures.py` (plan textured-fbx-previews).
  - **Inside the library, bounded by the pack.** `model_meta` gets `library_root` and, inside a
    pack, `pack_root` (`preview::model_meta_request`). The worker reads texture files only inside
    `library_root`, follows no symlink out of it, and searches by name only within the pack, or
    2 levels up without one. A request without a `library_root` that contains the model reads no
    texture file at all.
  - **At most 1024 px.** Every texture in a preview GLB is downscaled to 1024 px on its longest
    side (`MAX_SIDE`), FBX/3DS and trimesh-branch (OBJ, glTF, GLB) alike: JPEG when opaque, PNG
    when its alpha is a cutout or, in the trimesh branch, any alpha.
  - **A texture failure never fails a preview.** A missing, unreadable or too large texture
    leaves the material its color, and the preview still succeeds.
  - **Preview changes reach existing libraries through a version.** `worker.py` declares
    `PREVIEW_VERSION`, each `model_meta` result carries it, and `complete_job` stores it in
    `assets.preview_version`. When previews improve, bump it together with
    `model_preview_regen::MODEL_PREVIEW_VERSION` (a Rust test keeps the two equal): the
    `model_preview_version` pass in `library_meta` then requeues the stale `done` FBX/3DS items
    the queue rules allow, rather than a migration or a manual Re-generate.
  - **Bookkeeping stays out of `metadata`.** `preview_version` and the `preview_textures` report
    have their own `assets` columns (`db::add_preview_columns`). `metadata` is indexed by
    `assets_fts`, and the report's words and texture names would make searches match.
  - **The pass trusts only the running worker.** It requeues only while the worker process
    serving the queue has declared, through `engine_info`, a version of at least
    `MODEL_PREVIEW_VERSION`, never from a file on disk. Before any answer it returns silently,
    and below the constant it requeues nothing and warns.
  - **The key waits for the work.** The pass records `model_preview_version` only once no stale
    FBX/3DS preview is left, done or waiting, so jobs an older process served are redone later.
  - `packages/preview-engine/tools/measure_textures.py` measures all of this on a real library
    without writing to it. Run it under `scripts/memory-cap.sh`.
- **A changed model gets a fresh preview.** An index run that finds a changed file that takes a
  preview (`preview::needs_preview`) marks it `pending` and queues a job, keeping its thumbnail
  (`watcher::commit_asset_batch`), and the pass it ends with takes a group member or a pictured
  item back off the queue. A model's job only writes its preview GLB, and the frontend renders
  the picture (`modelThumbnailer`), so an asset with a picture keeps it at `generating` until
  `preview::save_model_render` stores the PNG under a new name, which also makes the webview load
  it rather than its cached copy (`complete_job`, `AWAITING_RENDER`). A first preview holds the
  GLB as its `thumbnail_path` until then. A render that fails moves a `generating` asset to
  `error`, its picture kept, so Regenerate can retry it (`fail_model_render`). A new render
  replaces the file it follows, so the frontend refreshes its group's card, which may show it
  as a stand-in (`onModelRendered`). `complete_job` bumps `preview_revision` with each GLB, and a
  render or a failure names the revision it was listed with, so one of a replaced GLB is
  dropped and the row keeps waiting on the newer one. A staged file with the previous build's bytes keeps its
  mtime, so a Rebuild queues nothing for it.
- **Source hashes are a memo.** `file_hashes` (library DB) holds a sha256 per file path,
  relative to the library root, with the size and mtime (nanoseconds) it was taken at. Only the
  game export's Check writes it (`export::hashes`): a row is used while the file keeps that size
  and mtime, else the file is hashed again, and fresh hashes are saved in 200-row transactions
  after the Check reads its files. Nothing prunes rows of files that went away, so never read a
  row as proof a file exists, and don't treat the table as authoritative: it can always be
  dropped and refilled.

## Python preview worker

`make deps` creates the dev venv at `packages/preview-engine/.venv` with `uv sync --frozen`.
Dependencies live in `pyproject.toml` and `uv.lock`: change them with `uv add`/`uv remove` in that
directory and commit the lockfile. The app finds the worker in this order (`find_preview_worker`
in `preview.rs`):

1. `OPENDAM_PYTHON` and `OPENDAM_WORKER`, if set.
2. The installed engine, `${XDG_DATA_HOME:-~/.local/share}/opendam/preview-engine`.
3. `packages/preview-engine` in a checkout, searched from the working directory and the executable
   directory upward.

The engine's `.venv/bin/python` runs `worker.py`, or `python3` on `PATH` if it has no `.venv`.
After `make install`, `make dev` also runs the installed engine, so to test changes to `worker.py`,
run `make uninstall` or set `OPENDAM_WORKER` and `OPENDAM_PYTHON` to the checkout's files. The
worker's stderr goes to the app log under the `preview_worker` target.

## Memory-heavy tools

Agent processes share Mission Control's cgroup, so one runaway process can get the whole session
OOM-killed. That happened four times on 2026-10-17 (02:44, 10:41, 12:03 and 15:39), when the scroll
bench's WebKit web process reached 15 to 20 GB in `checks` mode. The cause was the grid cards'
`backdrop-filter` (see "No `backdrop-filter` in the grid or the list"), but keep the cap.

- **Run them under `scripts/memory-cap.sh`.** It runs a command in its own systemd user scope
  with `MemoryMax` (`OPENDAM_MEMORY_MAX`, default `10G`) and no swap, keeps its exit status and
  says when the cap killed it (status 137). Without `systemd-run --user` it warns and runs the
  command uncapped. `bun run dev` and `bun run build` (so `make dev`, `make build` and
  `make install`) and the app inside `scroll-bench.sh` already go through it. Wrap anything else
  that starts the app or a webview, such as `./src-tauri/target/debug/opendam-desktop`, yourself.
- **Never run two benchmarks at once.** Other worktrees run them too: check that
  `pgrep -f '^bash .*scroll-bench\.sh'` finds nothing first.
- **A capped run that gets OOM-killed is a finding, not a flake.** Report it, with the scenario
  that was running. Don't rerun it in a loop or raise the cap to get past it.

## Working rules

- **Branches:** `feat/<topic>`, `fix/<topic>` or `chore/<topic>`, created from an up-to-date
  `origin/main`.
- **Commits:** [Conventional Commits](https://www.conventionalcommits.org/) (`feat: ...`,
  `fix: ...`, `chore: ...`, `docs: ...`, `refactor: ...`, `test: ...`).
- **Never merge.** Push the branch and open a pull request; the owner merges.
- **Tests run by file.** Locally, run only the tests you added, changed or are fixing, by file or
  by name, and leave the full suite to CI's test job:
  - TypeScript: `cd apps/desktop && bun test src/utils/format.test.ts` (or `-t '<name>'`). Tests
    sit beside the code as `*.test.ts`.
  - Rust: `cd apps/desktop/src-tauri && cargo nextest run db::tests` (a test-name filter). Unit
    tests live in a `#[cfg(test)] mod tests` in the module they test; `db::memory_library_pool()`
    gives a test an in-memory SQLite database with the library schema.
  - Blender-backed Rust tests find Blender through `OPENDAM_BLENDER`
    (`export::blender::test_blender`): without it they skip with a message, and under `CI` they
    fail. Run them with `OPENDAM_BLENDER=/usr/bin/blender cargo nextest run export::blender`.
    `BLENDER_SERIES` and the pin in `.github/blender.env` move together, which a test checks.
  - Python: `cd packages/preview-engine && uv run --frozen pytest tests/test_fbx_scene.py` (or
    `-k '<name>'`). Tests live in `packages/preview-engine/tests/` and import `worker` directly.
  - JUnit: bun writes `apps/desktop/test-results/junit.xml`, whose `file` attribute names each
    test's file. nextest writes `apps/desktop/src-tauri/target/nextest/ci/junit.xml`, which names
    no file: `classname` is the test binary and `name` the module path, so `db::tests::x` in
    `opendam-desktop` is in `src/db.rs`.
- **Commit attribution:** commits are authored by the human owner alone. Never add an agent as a
  co-author: no `Co-Authored-By` trailer naming Claude or any other agent, whatever a harness's
  default attribution says. This applies to every commit, including squash and merge messages.
- **Writing style:** use plain dashes (`-`) only, never em dashes, in code, comments, docs, commit
  messages and PR text.
