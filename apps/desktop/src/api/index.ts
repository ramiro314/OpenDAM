import { invoke } from '@tauri-apps/api/core';
import type {
  AppVersion,
  Asset,
  GroupMember,
  Library,
  Collection,
  FacetCounts,
  FolderCounts,
  FolderNode,
  PackCard,
  PackDetail,
  PackEdit,
  PackOrigin,
  PackRef,
  Tag,
  TagPatch,
  SelectionPatch,
  SelectionSummary,
  AddLibraryPayload,
  SearchPayload,
  SearchQuery,
  SearchResult,
  PreviewJob,
  PendingModelThumbnail,
  SavedModelThumbnail,
  PreviewProgress,
  AiProvider,
  AiSettings,
  AnthropicAccess,
  ClaudePlanStatus,
  AiSettingsPatch,
  BlenderStatus,
  ExportCheck,
  ExportEditPatch,
  ExportOutcome,
  ExportSettings,
  ExportSettingsPatch,
  ImportCache,
  ImportSettings,
  ImportSettingsPatch,
  ImportTools,
  GameDetail,
  ProviderStatus,
  AutotagMode,
  ConnectionTest,
  AutotagProviderOption,
  AutotagScope,
  AutotagLastUsed,
  AutotagSuggestion,
  RunSummary,
  StartedRun,
  RunEstimate,
  ReviewProposal,
  ProposalDecision,
  DriftChosen,
  DriftSeen,
  RemovePreview,
  DriftDifference,
  ImportPackSteps,
  ImportRequest,
  ImportRun,
  ImportScan,
  ImportStepRecord,
  ImportSummary,
  ImportLocated,
  ImportTree,
  ImportPipeline,
  PlaceStep,
} from '../types';

/** Thin wrapper around Tauri IPC commands */
export const api = {
  // Libraries
  addLibrary: (payload: AddLibraryPayload) => invoke<Library>('add_library', { payload }),
  listLibraries: () => invoke<Library[]>('list_libraries'),
  removeLibrary: (id: string) => invoke<void>('remove_library', { id }),
  refreshLibrary: (id: string) => invoke<void>('refresh_library', { id }),
  refreshAllLibraries: () => invoke<void>('refresh_all_libraries'),

  // Assets
  searchAssets: (payload: SearchPayload) => invoke<SearchResult>('search_assets', { payload }),
  /** The ids of results `offset..offset + limit` of `query`, in the order of its pages */
  searchAssetIds: (query: SearchQuery, offset: number, limit: number) =>
    invoke<string[]>('search_asset_ids', { query, offset, limit }),
  /** The absolute file path of each asset of `ids` that still exists, in the order given */
  assetPaths: (ids: string[]) => invoke<string[]>('asset_paths', { ids }),
  /** Favorites all of `ids` unless all already are, else unfavorites them; returns the state set */
  toggleFavorite: (ids: string[]) => invoke<boolean>('toggle_favorite', { ids }),
  /** The tags, collections, favorites, rating and label of a selection of any size */
  selectionSummary: (ids: string[]) => invoke<SelectionSummary>('selection_summary', { ids }),
  /** Sets the patch's fields on every asset of `ids` and its group */
  updateAssets: (ids: string[], patch: SelectionPatch) =>
    invoke<void>('update_assets', { ids, patch }),
  /** Adds tag `tagId` to every asset of `ids` and its group with `on`, else removes it */
  setAssetsTag: (ids: string[], tagId: string, on: boolean) =>
    invoke<void>('set_assets_tag', { ids, tagId, on }),
  /** How many files deleting `ids` moves to the trash, each item's group and renders included */
  deleteFileCount: (ids: string[]) => invoke<number>('delete_file_count', { ids }),
  getAsset: (id: string) => invoke<Asset>('get_asset', { id }),
  /** The files of the group `id` belongs to, main item first; a file on its own alone */
  getGroupMembers: (id: string) => invoke<GroupMember[]>('get_group_members', { id }),
  updateAsset: (id: string, patch: Partial<Asset>) => invoke<Asset>('update_asset', { id, patch }),
  deleteAsset: (id: string, deleteFile?: boolean) =>
    invoke<void>('delete_asset', { id, deleteFile: deleteFile ?? true }),
  deleteAssets: (ids: string[], deleteFile?: boolean) =>
    invoke<void>('delete_assets', { ids, deleteFile: deleteFile ?? true }),
  renameAsset: (id: string, newName: string) => invoke<Asset>('rename_asset', { id, newName }),

  // Folder tree: the children of one node, `''` being the library root
  getFolders: (libraryId: string, parentPath: string) =>
    invoke<FolderNode[]>('get_folders', { libraryId, parentPath }),
  /** The packs below `underPath` in each of `libraryIds`, or in every library when null */
  getPacks: (libraryIds: string[] | null, underPath: string) =>
    invoke<PackCard[]>('get_packs', { libraryIds, underPath }),
  /** The pack holding `path`: the innermost pack at or above it, or null when none does */
  getPackDetail: (libraryId: string, path: string) =>
    invoke<PackDetail | null>('get_pack_detail', { libraryId, path }),
  /** Saves an edit to the folder's pack, reruns the structure pass, then emits `library:updated` */
  setPackOverride: (libraryId: string, path: string, edit: PackEdit) =>
    invoke<void>('set_pack_override', { libraryId, path, edit }),
  /** The game export's origin for the pack at `path`, without yours, or null when no pack is there */
  getInferredPackOrigin: (libraryId: string, path: string) =>
    invoke<PackOrigin | null>('get_inferred_pack_origin', { libraryId, path }),
  /** The pack "Use as pack cover" on the asset sets: the innermost one holding the image */
  getCoverPack: (assetId: string) => invoke<PackRef | null>('get_cover_pack', { assetId }),
  /** Tags every file below the folder and their groups' members; returns how many */
  tagFolder: (libraryId: string, folderPath: string, tagId: string) =>
    invoke<number>('tag_folder', { libraryId, folderPath, tagId }),
  /** Adds every file below the folder and their groups' members to a collection */
  collectFolder: (libraryId: string, folderPath: string, collectionId: string) =>
    invoke<number>('collect_folder', { libraryId, folderPath, collectionId }),

  // Live counts while search text or a filter is active, each the grid's total for its value
  getFacetCounts: (query: SearchQuery) => invoke<FacetCounts>('get_facet_counts', { query }),
  getFolderCounts: (query: SearchQuery, libraryId: string, parentPaths: string[]) =>
    invoke<FolderCounts>('get_folder_counts', { query, libraryId, parentPaths }),

  // Tags
  listTags: () => invoke<Tag[]>('list_tags'),
  createTag: (name: string, parentId?: string) => invoke<Tag>('create_tag', { name, parentId }),
  updateTag: (id: string, patch: TagPatch) => invoke<Tag>('update_tag', { id, patch }),
  deleteTag: (id: string) => invoke<void>('delete_tag', { id }),

  // Collections
  listCollections: () => invoke<Collection[]>('list_collections'),
  createCollection: (
    name: string,
    description?: string,
    parentId?: string,
    isSmart?: boolean,
    filterSpec?: string
  ) =>
    invoke<Collection>('create_collection', {
      name,
      description,
      parentId,
      isSmart,
      filterSpec,
    }),
  addToCollection: (collectionId: string, assetIds: string[]) =>
    invoke<void>('add_to_collection', { collectionId, assetIds }),
  removeFromCollection: (collectionId: string, assetIds: string[]) =>
    invoke<void>('remove_from_collection', { collectionId, assetIds }),
  deleteCollection: (id: string) => invoke<void>('delete_collection', { id }),

  // Preview
  requestPreview: (assetIds: string[]) => invoke<void>('request_preview', { assetIds }),
  getPreviewJobs: () => invoke<PreviewJob[]>('get_preview_jobs'),
  getPreviewProgress: () => invoke<PreviewProgress>('get_preview_progress'),
  listPendingModelThumbnails: (limit: number) =>
    invoke<PendingModelThumbnail[]>('list_pending_model_thumbnails', { limit }),
  /**
   * Sends the PNG as a raw body. Returns the saved thumbnail's path and the asset's group, or null
   * when a newer GLB than `revision` exists and the render was dropped.
   */
  saveModelThumbnail: (assetId: string, revision: number, png: Uint8Array) =>
    invoke<SavedModelThumbnail | null>('save_model_thumbnail', png, {
      headers: { 'asset-id': assetId, 'preview-revision': String(revision) },
    }),
  /** Reports a render that failed; returns whether the asset moved to `error`. */
  failModelThumbnail: (assetId: string, revision: number) =>
    invoke<boolean>('fail_model_thumbnail', { assetId, revision }),

  // Reveal in file manager / open with default app
  revealInFileManager: (filePath: string) => invoke<void>('reveal_in_file_manager', { filePath }),
  openWithDefault: (filePath: string) => invoke<void>('open_with_default', { filePath }),
  /** Opens an http(s) address, such as a pack's source URL, in the browser */
  openUrl: (url: string) => invoke<void>('open_url', { url }),

  // AI tagging settings. Keys are write-only: no command returns one.
  getAiSettings: () => invoke<AiSettings>('get_ai_settings'),
  setAiSettings: (patch: AiSettingsPatch) => invoke<AiSettings>('set_ai_settings', { patch }),
  /** Saves `key` in the OS keyring, or clears the saved key when `key` is null */
  setApiKey: (provider: AiProvider, key: string | null) =>
    invoke<ProviderStatus>('set_api_key', { provider, key }),
  getAppVersion: () => invoke<AppVersion>('get_app_version'),
  getProviderStatus: () => invoke<ProviderStatus[]>('get_provider_status'),
  /** `claude`'s path, version and login, read from the cleaned environment runs use */
  getClaudePlanStatus: () => invoke<ClaudePlanStatus>('get_claude_plan_status'),
  /** One small request to `model` or the saved model, with the API key or on your Claude plan */
  testProvider: (provider: AiProvider, model?: string, access?: AnthropicAccess) =>
    invoke<ConnectionTest>('test_provider', {
      provider,
      model: model ?? null,
      access: access ?? null,
    }),

  // Game export settings. An export root in or around a library is refused.
  getExportSettings: () => invoke<ExportSettings>('get_export_settings'),
  setExportSettings: (patch: ExportSettingsPatch) =>
    invoke<ExportSettings>('set_export_settings', { patch }),
  /** Deletes every open library's export cache, returning how many it deleted */
  clearExportCache: () => invoke<number>('clear_export_cache'),
  /** The Blender at `path` (null is `blender` on PATH), its version, and whether exports accept it */
  getBlenderStatus: (path: string | null) => invoke<BlenderStatus>('get_blender_status', { path }),

  // Pack import settings. A cap systemd can't read or a relative path is refused.
  getImportSettings: () => invoke<ImportSettings>('get_import_settings'),
  setImportSettings: (patch: ImportSettingsPatch) =>
    invoke<ImportSettings>('set_import_settings', { patch }),
  /** assimp at `assimpPath` and the Unreal Editor below `unrealEditorRoot` (null: the defaults),
   * as typed, and whether UnityPy imports */
  getImportTools: (assimpPath: string | null, unrealEditorRoot: string | null) =>
    invoke<ImportTools>('get_import_tools', { assimpPath, unrealEditorRoot }),
  getImportCache: () => invoke<ImportCache>('get_import_cache'),
  /** Empties the conversion cache, refused while an import runs, returning its size after */
  clearImportCache: () => invoke<ImportCache>('clear_import_cache'),
  /**
   * Checks a domain collection: its assets, the problems that refuse its export and the diff
   * against the previous bundle. With no problem, it stages the bundle for `exportBundle`.
   */
  checkExport: (domainId: string) => invoke<ExportCheck>('check_export', { domainId }),
  /** Swaps the domain's checked bundle in, unless anything the Check read changed since */
  exportBundle: (domainId: string) => invoke<ExportOutcome>('export_bundle', { domainId }),
  /** Deletes the bundle the domain's last Check staged */
  discardExport: (domainId: string) => invoke<void>('discard_export', { domainId }),
  /**
   * What the Game tab shows for an asset: what it exports as, its name inferred and yours, and
   * the problems naming it in its domains' Checks. Null when it doesn't export.
   */
  getGameDetail: (assetId: string) => invoke<GameDetail | null>('get_game_detail', { assetId }),
  /** Writes your export edits to the asset's group (an image's to its texture set), returning the ids written */
  setExportEdit: (assetId: string, patch: ExportEditPatch) =>
    invoke<string[]>('set_export_edit', { assetId, patch }),
  /**
   * The path of a GLB of the model as the next export writes it, normalized with your facing.
   * Blender writes it when the export cache holds none; the error says why it can't.
   */
  showAsExported: (assetId: string) => invoke<string>('show_as_exported', { assetId }),

  // Auto-tagging runs. Progress arrives as `autotag:updated` events.
  listAutotagProviders: () => invoke<AutotagProviderOption[]>('list_autotag_providers'),
  estimateAutotagRun: (scope: AutotagScope, provider: string, mode: AutotagMode) =>
    invoke<RunEstimate>('estimate_autotag_run', { scope, provider, mode }),
  /** `inline` is "Suggest tags" on one asset, which sends no desktop notification */
  startAutotagRun: (scope: AutotagScope, provider: string, mode: AutotagMode, inline = false) =>
    invoke<StartedRun>('start_autotag_run', { scope, provider, mode, inline }),
  getAutotagLastUsed: () => invoke<AutotagLastUsed>('get_autotag_last_used'),
  getAutotagSuggestions: (assetId: string) =>
    invoke<AutotagSuggestion[]>('get_autotag_suggestions', { assetId }),
  listAutotagRuns: () => invoke<RunSummary[]>('list_autotag_runs'),
  pauseAutotagRun: (runId: string) => invoke<void>('pause_autotag_run', { runId }),
  /** Fails, leaving the run paused, when its provider isn't ready */
  resumeAutotagRun: (runId: string) => invoke<void>('resume_autotag_run', { runId }),
  /** Resumes every paused run whose provider is ready; returns how many */
  resumeAllAutotagRuns: () => invoke<number>('resume_all_autotag_runs'),
  cancelAutotagRun: (runId: string) => invoke<void>('cancel_autotag_run', { runId }),
  getAutotagProposals: (runId: string) =>
    invoke<ReviewProposal[]>('get_autotag_proposals', { runId }),
  /** Applies the review; returns the run's status afterwards */
  reviewAutotagProposals: (runId: string, decisions: ProposalDecision[]) =>
    invoke<string>('review_autotag_proposals', { runId, decisions }),
  /** Undo, or Finish undo on a partly undone run; returns `undone` or `undo_partial` */
  undoAutotagRun: (runId: string) => invoke<string>('undo_autotag_run', { runId }),
  /** Starts "Retry of <label>" over the run's failed assets; the run itself doesn't change */
  retryFailedAutotagRun: (runId: string) =>
    invoke<StartedRun>('retry_failed_autotag_run', { runId }),
  /** Clears one stopped run, or with none every finished run; returns how many it cleared */
  clearAutotagRuns: (runId: string | null = null) =>
    invoke<number>('clear_autotag_runs', { runId }),

  // Pack import. Progress arrives as `import:progress` events, run changes as `import:updated`.
  /** An original's candidate packs, each with its default target, steps and tree; writes nothing */
  scanImport: (libraryId: string, originalPath: string) =>
    invoke<ImportScan>('scan_import', { libraryId, originalPath }),
  /**
   * The tree one source of an original builds with these place steps; writes nothing. With
   * `unreal`, the estimate of the zip's Unreal project.
   */
  previewImport: (
    libraryId: string,
    originalPath: string,
    variant: string | null,
    subpath: string | null,
    pipeline: ImportPipeline | null,
    place: PlaceStep[],
    unreal = false
  ) =>
    invoke<ImportTree>('preview_import', {
      libraryId,
      originalPath,
      variant,
      subpath,
      pipeline,
      place,
      unreal,
    }),
  /**
   * Why the library would refuse this target for a new pack, or with `packId` as that pack's new
   * target, or null when it is free
   */
  checkImportTarget: (libraryId: string, target: string, packId: string | null = null) =>
    invoke<string | null>('check_import_target', { libraryId, target, packId }),
  /** Moves a pack's target; refused for a built pack or one with a run queued or running */
  setImportTarget: (libraryId: string, packId: string, target: string) =>
    invoke<void>('set_import_target', { libraryId, packId, target }),
  getImportSteps: (libraryId: string, packId: string) =>
    invoke<ImportPackSteps>('get_import_steps', { libraryId, packId }),
  /**
   * Replaces a pack's steps, refused while a run for it is queued or running, or once its steps
   * moved on from `recipeRev`; returns the new `recipeRev`
   */
  setImportSteps: (
    libraryId: string,
    packId: string,
    steps: ImportStepRecord[],
    recipeRev: number
  ) => invoke<number>('set_import_steps', { libraryId, packId, steps, recipeRev }),
  /** How the pack's folder differs from its manifest, each difference with its choices */
  checkImportDrift: (libraryId: string, packId: string) =>
    invoke<DriftDifference[]>('check_import_drift', { libraryId, packId }),
  /**
   * Queues a rebuild from the pack's current steps, with a choice for each outside change;
   * refused while a run for it is live, or when the choices don't answer the folder now
   */
  rebuildImportPack: (libraryId: string, packId: string, drift: DriftChosen[] = []) =>
    invoke<ImportRun>('rebuild_import_pack', { libraryId, packId, drift }),
  /** What Remove import would delete in the pack, and how its folder differs from that now */
  checkImportRemove: (libraryId: string, packId: string) =>
    invoke<RemovePreview>('check_import_remove', { libraryId, packId }),
  /**
   * Queues the pack's Remove, with its outside changes as the confirmation showed them; refused
   * while a run for it is live, or when the folder differs otherwise now
   */
  removeImportPack: (libraryId: string, packId: string, drift: DriftSeen[]) =>
    invoke<ImportRun>('remove_import_pack', { libraryId, packId, drift }),
  /** Records one pack's import and queues its first build */
  startImport: (request: ImportRequest) => invoke<ImportRun>('start_import', { request }),
  /** Fails with "Finishing, can't cancel now" once the build holds the library's lock */
  cancelImportRun: (libraryId: string, runId: string) =>
    invoke<void>('cancel_import_run', { libraryId, runId }),
  listImports: (libraryId: string) => invoke<ImportSummary[]>('list_imports', { libraryId }),
  /** The imports, once each original was checked by size and mtime (hashed only when changed) */
  checkImportOriginals: (libraryId: string) =>
    invoke<ImportSummary[]>('check_import_originals', { libraryId }),
  /**
   * Locate original: re-points the imports of `originalPath` at `path` when it is the same file
   * by sha256; another file is used only once its `sha256` is passed back (Use this file)
   */
  locateImportOriginal: (
    libraryId: string,
    originalPath: string,
    path: string,
    sha256: string | null = null
  ) => invoke<ImportLocated>('locate_import_original', { libraryId, originalPath, path, sha256 }),
  listImportRuns: (libraryId: string) => invoke<ImportRun[]>('list_import_runs', { libraryId }),
};
