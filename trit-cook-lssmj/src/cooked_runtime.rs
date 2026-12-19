//! Reference-counted LSSMJ cooked asset runtime with atomic switching.
//!
//! [`CookedAssetRuntime`] owns the verified `trit-assets` watcher
//! ([`RuntimeHotReload`]) and the active [`LssmjRuntimeAssets`] built from it.
//! Switching to a newly cooked manifest is **atomic** with respect to the
//! active LSSMJ library and an optional backend application callback:
//!
//! 1. The runtime layer re-reads and verifies the manifest file (`poll` or
//!    `reload_now`). A runtime-layer failure keeps the old LSSMJ assets and the
//!    old generation, records [`last_error`](CookedAssetRuntime::last_error)
//!    and returns [`LssmjLoadError::HotReload`].
//! 2. The new manifest is converted with [`build_lssmj_assets`]; a conversion
//!    failure keeps the old assets and records the error.
//! 3. The caller's `apply` callback receives the new
//!    [`lssmj_assets::AssetLibrary`]. Only when it returns `Ok(())` are the new
//!    assets committed: `self.assets` is replaced, `generation` is incremented,
//!    the error is cleared and reference counts are updated. If `apply` fails
//!    (or conversion failed), the old assets stay active, `generation` and
//!    reference counts are unchanged, the error is recorded and returned.
//!
//! After a failed step 2 or 3 the runtime layer has already accepted the new
//! manifest, so a plain `poll` of the unchanged manifest file yields nothing
//! new. To make retries deterministic the runtime remembers the pending switch
//! (`pending_retry`): the next [`poll_and_apply`](CookedAssetRuntime::poll_and_apply),
//! [`poll`](CookedAssetRuntime::poll), [`retry`](CookedAssetRuntime::retry) or
//! [`reload_and_apply`](CookedAssetRuntime::reload_and_apply) retries the
//! pending manifest instead of returning `Ok(None)`. A manifest parse or cache
//! verification failure (`HotReload`) has no pending switch (the runtime layer
//! kept its previous library), so [`retry`](CookedAssetRuntime::retry) and
//! [`reload_and_apply`](CookedAssetRuntime::reload_and_apply) force a re-read
//! of the current manifest file.
//!
//! # Reference counting and eviction
//!
//! [`CookedAssetRuntime::acquire`] / [`CookedAssetRuntime::release`] maintain a
//! per-GUID reference count for GUIDs loaded in the active assets
//! ([`LssmjRuntimeAssets::asset_info`]). Counts are preserved across hot
//! switches for GUIDs that are still loaded; refs to GUIDs that disappeared are
//! moved to a leaked table ([`CookedAssetRuntime::leaked_references`]) and
//! reported in [`CookedApplyReport::missing_refs`].
//!
//! [`CookedAssetRuntime::unload_unreferenced`] rebuilds the active library from
//! the subset of the active manifest reachable from referenced GUIDs through
//! [`LoadedAssetInfo::dependencies`] (the dependency closure). All other
//! manifest entries are unloaded; with no references the whole library is
//! unloaded (documented behavior). Unloading replaces the active assets and the
//! self-maintained active manifest; the watcher's file fingerprint is
//! untouched, so polling an unchanged manifest does not resurrect unloaded
//! entries. Forcing a re-read of the manifest file
//! ([`reload_and_apply`](CookedAssetRuntime::reload_and_apply) /
//! [`reload_now_and_apply`](CookedAssetRuntime::reload_now_and_apply)) loads
//! the full manifest file again, restoring entries that were previously
//! unloaded.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lssmj_assets::AssetLibrary;
use lssmj_scene_wgpu::SceneWgpuBackend;
use trit_assets::{ReloadReport, RuntimeAssetLibrary, RuntimeHotReload};
use trit_cook::{AssetGuid, CookManifest};

use crate::runtime::{LssmjLoadError, LssmjRuntimeAssets, build_lssmj_assets};

/// Which change happened to one GUID during a cooked asset switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookedAssetChangeKind {
    /// The GUID is present only in the new manifest.
    Added,
    /// The GUID is present in both manifests with a different entry.
    Updated,
    /// The GUID is present only in the old manifest.
    Removed,
}

/// One per-GUID change of a cooked asset switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookedAssetChange {
    /// Affected asset GUID.
    pub guid: AssetGuid,
    /// Kind of change.
    pub kind: CookedAssetChangeKind,
}

/// Result of a successful atomic cooked asset switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookedApplyReport {
    /// Generation of the newly active assets (starts at `1` after `new` and
    /// increases by one on every successful switch).
    pub generation: u64,
    /// Manifest diff and verification counters between the previously active
    /// manifest and the newly active manifest.
    pub reload: ReloadReport,
    /// Per-GUID changes derived from `reload.added`, `reload.updated` and
    /// `reload.removed`, sorted ascending by GUID.
    pub changes: Vec<CookedAssetChange>,
    /// Number of textures in the newly active LSSMJ library.
    pub textures: usize,
    /// Number of models in the newly active LSSMJ library.
    pub models: usize,
    /// Number of materials in the newly active LSSMJ library.
    pub materials: usize,
    /// Ascending GUIDs that had outstanding references but are no longer
    /// loaded; their reference counts were moved to the leaked table.
    pub missing_refs: Vec<AssetGuid>,
    /// `true` when the switch was committed after the caller's `apply`
    /// callback succeeded (also `true` for `apply_to_backend` driven
    /// switches), `false` for switches that only rebuilt the LSSMJ library
    /// (`poll`, `retry` without a callback).
    pub backend_applied: bool,
}

/// Result of [`CookedAssetRuntime::unload_unreferenced`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnloadReport {
    /// Ascending GUIDs of the previous active manifest that were evicted.
    pub unloaded_guids: Vec<AssetGuid>,
    /// Ascending GUIDs of the previous active manifest that were kept
    /// (referenced directly or reachable through the dependency closure).
    pub kept_guids: Vec<AssetGuid>,
    /// Texture ids removed from the active library, sorted ascending.
    pub removed_textures: Vec<u64>,
    /// Model ids removed from the active library, sorted ascending.
    pub removed_models: Vec<u64>,
    /// Material asset ids removed from the active library, sorted ascending.
    pub removed_materials: Vec<u64>,
}

/// Reference-counted runtime for LSSMJ cooked assets with atomic hot switching.
///
/// See the [module documentation](self) for the exact atomic switch, retry,
/// reference-count and unload semantics.
#[derive(Debug)]
pub struct CookedAssetRuntime {
    runtime: RuntimeHotReload,
    assets: LssmjRuntimeAssets,
    active_manifest: CookManifest,
    cache_root: PathBuf,
    generation: u64,
    refs: BTreeMap<AssetGuid, u32>,
    leaked_refs: BTreeMap<AssetGuid, u32>,
    last_error: Option<String>,
    pending_retry: bool,
    pending_reload: Option<ReloadReport>,
}

impl CookedAssetRuntime {
    /// Performs the initial load.
    ///
    /// Creates the [`RuntimeHotReload`] watcher (which verifies every artifact
    /// against `cache_root`) and builds the initial [`LssmjRuntimeAssets`].
    /// The initial generation is `1`; no GUID is referenced yet.
    pub fn new(
        cache_root: impl Into<PathBuf>,
        manifest_path: impl Into<PathBuf>,
    ) -> Result<Self, LssmjLoadError> {
        let cache_root = cache_root.into();
        let runtime = RuntimeHotReload::new(cache_root.clone(), manifest_path)?;
        let assets = build_lssmj_assets(runtime.library())?;
        let active_manifest = runtime.library().manifest().clone();
        Ok(Self {
            runtime,
            assets,
            active_manifest,
            cache_root,
            generation: 1,
            refs: BTreeMap::new(),
            leaked_refs: BTreeMap::new(),
            last_error: None,
            pending_retry: false,
            pending_reload: None,
        })
    }

    /// The currently active LSSMJ runtime assets (library plus index).
    pub fn assets(&self) -> &LssmjRuntimeAssets {
        &self.assets
    }

    /// The currently active LSSMJ runtime library.
    pub fn library(&self) -> &AssetLibrary {
        self.assets.library()
    }

    /// Generation of the active assets: `1` initially, plus one per successful
    /// switch. Unloading does not change the generation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The underlying `trit-assets` hot-reload watcher.
    pub fn hot_reload(&self) -> &RuntimeHotReload {
        &self.runtime
    }

    /// The manifest file being watched.
    pub fn manifest_path(&self) -> &Path {
        self.runtime.manifest_path()
    }

    /// Error recorded by the most recent failed switch, reference operation,
    /// unload or backend application; cleared by the next successful switch or
    /// unload.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Number of outstanding references to `guid` (`0` when none or unknown).
    pub fn references(&self, guid: AssetGuid) -> u32 {
        self.refs.get(&guid).copied().unwrap_or(0)
    }

    /// Ascending GUIDs with a non-zero reference count.
    pub fn referenced_guids(&self) -> Vec<AssetGuid> {
        self.refs
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(guid, _)| *guid)
            .collect()
    }

    /// Sum of all outstanding reference counts.
    pub fn total_refs(&self) -> u32 {
        self.refs
            .values()
            .copied()
            .fold(0u32, |total, count| total.saturating_add(count))
    }

    /// Reference counts that were moved to the leaked table because their GUID
    /// disappeared during a hot switch.
    pub fn leaked_references(&self, guid: AssetGuid) -> u32 {
        self.leaked_refs.get(&guid).copied().unwrap_or(0)
    }

    /// Ascending GUIDs with leaked reference counts.
    pub fn leaked_guids(&self) -> Vec<AssetGuid> {
        self.leaked_refs
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(guid, _)| *guid)
            .collect()
    }

    /// Whether a runtime-accepted manifest change is waiting to be applied.
    pub fn has_pending_switch(&self) -> bool {
        self.pending_retry
    }

    /// Acquires one reference to `guid` and returns the new count.
    ///
    /// # Errors
    ///
    /// - [`LssmjLoadError::UnknownGuid`] when `guid` is not loaded in the
    ///   active assets.
    /// - [`LssmjLoadError::RefCountOverflow`] when the count would exceed
    ///   `u32::MAX`.
    pub fn acquire(&mut self, guid: AssetGuid) -> Result<u32, LssmjLoadError> {
        if self.assets.asset_info(guid).is_none() {
            return Err(self.record_failure(LssmjLoadError::UnknownGuid(guid)));
        }
        let count = self.refs.get(&guid).copied().unwrap_or(0);
        let next = count
            .checked_add(1)
            .ok_or_else(|| self.record_failure(LssmjLoadError::RefCountOverflow(guid)))?;
        self.refs.insert(guid, next);
        Ok(next)
    }

    /// Releases one reference to `guid` and returns the remaining count.
    ///
    /// # Errors
    ///
    /// - [`LssmjLoadError::UnknownGuid`] when `guid` is not loaded in the
    ///   active assets.
    /// - [`LssmjLoadError::RefsUnderflow`] when `guid` has no outstanding
    ///   reference.
    ///
    /// On error the reference table is left unchanged.
    pub fn release(&mut self, guid: AssetGuid) -> Result<u32, LssmjLoadError> {
        if self.assets.asset_info(guid).is_none() {
            return Err(self.record_failure(LssmjLoadError::UnknownGuid(guid)));
        }
        let count = self.refs.get(&guid).copied().unwrap_or(0);
        if count == 0 {
            return Err(self.record_failure(LssmjLoadError::RefsUnderflow(guid)));
        }
        let remaining = count - 1;
        if remaining == 0 {
            self.refs.remove(&guid);
        } else {
            self.refs.insert(guid, remaining);
        }
        Ok(remaining)
    }

    /// Acquires one reference to every loaded source GUID and returns how many
    /// GUIDs were retained.
    pub fn retain_all(&mut self) -> Result<usize, LssmjLoadError> {
        let guids: Vec<AssetGuid> = self.assets.asset_infos().map(|info| info.guid).collect();
        for guid in &guids {
            self.acquire(*guid)?;
        }
        Ok(guids.len())
    }

    /// Polls the manifest file and switches the LSSMJ assets without invoking
    /// a backend callback (`backend_applied == false`).
    ///
    /// Equivalent to [`poll_and_apply`](Self::poll_and_apply) with a no-op
    /// apply callback; if a pending switch from an earlier failed switch
    /// exists it is retried first.
    pub fn poll(&mut self) -> Result<Option<CookedApplyReport>, LssmjLoadError> {
        self.poll_impl(false, |_| Ok(()))
    }

    /// Polls the manifest file and atomically switches the LSSMJ assets,
    /// calling `apply` with the **new** library before committing.
    ///
    /// - `Ok(None)`: the manifest file content is unchanged and no pending
    ///   switch exists.
    /// - `Ok(Some(report))`: the new manifest was converted, `apply` returned
    ///   `Ok(())` and the new assets are active.
    /// - `Err(_)`: the old assets stay active, generation and reference counts
    ///   are unchanged and the error is recorded in
    ///   [`last_error`](Self::last_error). A conversion or backend failure
    ///   leaves the pending switch armed so the next `poll_and_apply` (or
    ///   `retry`) retries it with `apply`.
    pub fn poll_and_apply<F>(
        &mut self,
        apply: F,
    ) -> Result<Option<CookedApplyReport>, LssmjLoadError>
    where
        F: FnMut(&AssetLibrary) -> Result<(), String>,
    {
        self.poll_impl(true, apply)
    }

    /// Forces the runtime layer to re-read and verify the current manifest
    /// file, then atomically switches the LSSMJ assets after `apply` succeeds.
    ///
    /// Unlike [`poll_and_apply`](Self::poll_and_apply) this always returns a
    /// report on success (an unchanged manifest yields an empty
    /// `reload.added` / `updated` / `removed` diff) and increments the
    /// generation. Re-reading the manifest file restores entries that were
    /// previously removed by [`unload_unreferenced`](Self::unload_unreferenced).
    pub fn reload_and_apply<F>(&mut self, apply: F) -> Result<CookedApplyReport, LssmjLoadError>
    where
        F: FnOnce(&AssetLibrary) -> Result<(), String>,
    {
        let mut once = Some(apply);
        let mut wrapper = |library: &AssetLibrary| -> Result<(), String> {
            match once.take() {
                Some(callback) => callback(library),
                None => Err("apply callback was already invoked".to_string()),
            }
        };
        self.reload_now_impl(true, &mut wrapper)
    }

    /// Alias of [`reload_and_apply`](Self::reload_and_apply).
    pub fn reload_now_and_apply<F>(&mut self, apply: F) -> Result<CookedApplyReport, LssmjLoadError>
    where
        F: FnOnce(&AssetLibrary) -> Result<(), String>,
    {
        self.reload_and_apply(apply)
    }

    /// Retries the last failed switch without a backend callback.
    ///
    /// When a runtime-accepted manifest change is pending this first polls the
    /// manifest file for a newer accepted manifest (which supersedes the
    /// pending one) and then attempts the conversion and switch again (no file
    /// change is needed to retry the pending manifest). Without a pending
    /// switch it forces a re-read of the current manifest file and switches on
    /// success (`backend_applied == false`). Callers that need the backend
    /// callback to run atomically should retry through
    /// [`poll_and_apply`](Self::poll_and_apply) or
    /// [`reload_and_apply`](Self::reload_and_apply).
    pub fn retry(&mut self) -> Result<Option<CookedApplyReport>, LssmjLoadError> {
        if self.pending_retry {
            let mut noop = |_: &AssetLibrary| Ok(());
            match self.runtime.poll() {
                Ok(Some(reload)) => {
                    self.pending_reload = Some(reload);
                }
                Ok(None) => {}
                Err(error) => {
                    return Err(self.record_failure(LssmjLoadError::HotReload(error.to_string())));
                }
            }
            self.try_switch(&mut noop, false).map(Some)
        } else {
            let mut noop = |_: &AssetLibrary| Ok(());
            self.reload_now_impl(false, &mut noop).map(Some)
        }
    }

    /// Applies the currently active library to a real LSSMJ GPU backend.
    ///
    /// Calls [`SceneWgpuBackend::apply_assets`] with
    /// [`library`](Self::library). On failure the error is wrapped in
    /// [`LssmjLoadError::Backend`] and recorded in
    /// [`last_error`](Self::last_error); the active assets are unchanged.
    pub fn apply_to_backend(
        &mut self,
        backend: &mut SceneWgpuBackend,
    ) -> Result<(), LssmjLoadError> {
        match backend.apply_assets(self.assets.library()) {
            Ok(()) => Ok(()),
            Err(message) => Err(self.record_failure(LssmjLoadError::Backend(message))),
        }
    }

    /// Polls the manifest file and atomically swaps the LSSMJ library and the
    /// real GPU backend.
    ///
    /// Reuses [`poll_and_apply`](Self::poll_and_apply) with
    /// `SceneWgpuBackend::apply_assets` as the apply callback: the new library
    /// is only committed to this runtime after the backend accepted it. If the
    /// backend rejects the new library, the runtime keeps the old assets; the
    /// caller can restore the backend with
    /// [`apply_to_backend`](Self::apply_to_backend).
    pub fn poll_and_apply_to_backend(
        &mut self,
        backend: &mut SceneWgpuBackend,
    ) -> Result<Option<CookedApplyReport>, LssmjLoadError> {
        self.poll_and_apply(|library| backend.apply_assets(library))
    }

    /// Unloads every manifest entry that is neither referenced nor reachable
    /// through the dependency closure of a referenced entry.
    ///
    /// The keep set starts from GUIDs with a non-zero reference count and is
    /// extended transitively through [`LoadedAssetInfo::dependencies`]. The
    /// active manifest is filtered to the keep set, verified into a new
    /// [`RuntimeAssetLibrary`], converted with [`build_lssmj_assets`] and
    /// swapped in atomically. With no references the keep set is empty and the
    /// whole library is unloaded (a valid empty library remains).
    ///
    /// Reference counts of kept GUIDs are preserved; the generation is
    /// unchanged. The watcher's file fingerprint is untouched, so polling an
    /// unchanged manifest keeps the filtered library; forcing a re-read of the
    /// manifest file loads the full manifest again.
    ///
    /// # Errors
    ///
    /// Returns an error (keeping the old assets) if a pending hot-reload switch
    /// is armed (resolve it with `retry`/`poll_and_apply` first), if a retained
    /// artifact is missing or corrupt in the cache, or if the filtered library
    /// fails to convert.
    pub fn unload_unreferenced(&mut self) -> Result<UnloadReport, LssmjLoadError> {
        if self.pending_retry {
            return Err(self.record_failure(LssmjLoadError::HotReload(
                "cannot unload while a hot reload switch is pending; resolve the pending switch first"
                    .to_string(),
            )));
        }

        let mut keep: BTreeSet<AssetGuid> = BTreeSet::new();
        let mut stack: Vec<AssetGuid> = self
            .refs
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(guid, _)| *guid)
            .collect();
        while let Some(guid) = stack.pop() {
            if !keep.insert(guid) {
                continue;
            }
            if let Some(info) = self.assets.asset_info(guid) {
                for dependency in &info.dependencies {
                    if !keep.contains(dependency) {
                        stack.push(*dependency);
                    }
                }
            }
        }

        let mut filtered = CookManifest::new();
        let mut kept_guids = Vec::new();
        let mut unloaded_guids = Vec::new();
        let mut insert_error = None;
        for entry in self.active_manifest.entries() {
            if keep.contains(&entry.guid) {
                if let Err(error) = filtered.insert(entry.clone()) {
                    insert_error = Some(LssmjLoadError::from(error));
                    break;
                }
                kept_guids.push(entry.guid);
            } else {
                unloaded_guids.push(entry.guid);
            }
        }
        if let Some(error) = insert_error {
            return Err(self.record_failure(error));
        }

        let old_textures: BTreeSet<u64> = self.assets.texture_ids().iter().copied().collect();
        let old_models: BTreeSet<u64> = self.assets.model_ids().iter().copied().collect();
        let old_materials: BTreeSet<u64> = self.assets.material_ids().iter().copied().collect();

        let filtered_runtime = match RuntimeAssetLibrary::new(&self.cache_root, filtered.clone()) {
            Ok(runtime) => runtime,
            Err(error) => return Err(self.record_failure(error.into())),
        };
        let new_assets = match build_lssmj_assets(&filtered_runtime) {
            Ok(assets) => assets,
            Err(error) => return Err(self.record_failure(error)),
        };

        let new_textures: BTreeSet<u64> = new_assets.texture_ids().iter().copied().collect();
        let new_models: BTreeSet<u64> = new_assets.model_ids().iter().copied().collect();
        let new_materials: BTreeSet<u64> = new_assets.material_ids().iter().copied().collect();
        let removed_textures: Vec<u64> = old_textures.difference(&new_textures).copied().collect();
        let removed_models: Vec<u64> = old_models.difference(&new_models).copied().collect();
        let removed_materials: Vec<u64> =
            old_materials.difference(&new_materials).copied().collect();

        self.assets = new_assets;
        self.active_manifest = filtered;
        self.last_error = None;

        Ok(UnloadReport {
            unloaded_guids,
            kept_guids,
            removed_textures,
            removed_models,
            removed_materials,
        })
    }

    fn poll_impl<F>(
        &mut self,
        backend_applied: bool,
        mut apply: F,
    ) -> Result<Option<CookedApplyReport>, LssmjLoadError>
    where
        F: FnMut(&AssetLibrary) -> Result<(), String>,
    {
        if self.pending_retry {
            // A newer accepted manifest supersedes the pending one; otherwise
            // retry the pending manifest without waiting for a file change.
            match self.runtime.poll() {
                Ok(Some(reload)) => {
                    self.pending_reload = Some(reload);
                }
                Ok(None) => {}
                Err(error) => {
                    return Err(self.record_failure(LssmjLoadError::HotReload(error.to_string())));
                }
            }
            return self.try_switch(&mut apply, backend_applied).map(Some);
        }
        match self.runtime.poll() {
            Ok(None) => Ok(None),
            Err(error) => Err(self.record_failure(LssmjLoadError::HotReload(error.to_string()))),
            Ok(Some(reload)) => {
                self.pending_retry = true;
                self.pending_reload = Some(reload);
                self.try_switch(&mut apply, backend_applied).map(Some)
            }
        }
    }

    fn reload_now_impl<F>(
        &mut self,
        backend_applied: bool,
        mut apply: F,
    ) -> Result<CookedApplyReport, LssmjLoadError>
    where
        F: FnMut(&AssetLibrary) -> Result<(), String>,
    {
        match self.runtime.reload_now() {
            Ok(reload) => {
                let had_pending = self.pending_retry && self.pending_reload.is_some();
                let unchanged = reload.added.is_empty()
                    && reload.updated.is_empty()
                    && reload.removed.is_empty();
                self.pending_retry = true;
                if !(had_pending && unchanged) {
                    self.pending_reload = Some(reload);
                }
                self.try_switch(&mut apply, backend_applied)
            }
            Err(error) => Err(self.record_failure(LssmjLoadError::HotReload(error.to_string()))),
        }
    }

    fn try_switch<F>(
        &mut self,
        apply: &mut F,
        backend_applied: bool,
    ) -> Result<CookedApplyReport, LssmjLoadError>
    where
        F: FnMut(&AssetLibrary) -> Result<(), String>,
    {
        let new_assets = match build_lssmj_assets(self.runtime.library()) {
            Ok(assets) => assets,
            Err(error) => return Err(self.record_failure(error)),
        };
        if let Err(message) = apply(new_assets.library()) {
            return Err(self.record_failure(LssmjLoadError::Backend(message)));
        }

        let new_manifest = self.runtime.library().manifest().clone();
        let stored = self.pending_reload.take().unwrap_or_default();
        let reload = diff_reports(
            &self.active_manifest,
            &new_manifest,
            stored.artifacts_verified,
            stored.total_bytes,
        );
        let report = self.commit_switch(new_assets, new_manifest, reload, backend_applied);
        self.pending_retry = false;
        self.pending_reload = None;
        self.last_error = None;
        Ok(report)
    }

    fn commit_switch(
        &mut self,
        new_assets: LssmjRuntimeAssets,
        new_manifest: CookManifest,
        reload: ReloadReport,
        backend_applied: bool,
    ) -> CookedApplyReport {
        let textures = new_assets.texture_count();
        let models = new_assets.model_count();
        let materials = new_assets.material_count();
        self.assets = new_assets;
        self.active_manifest = new_manifest;
        self.generation = self.generation.saturating_add(1);

        let removed_refs: Vec<(AssetGuid, u32)> = self
            .refs
            .iter()
            .filter(|(guid, count)| **count > 0 && self.assets.asset_info(**guid).is_none())
            .map(|(guid, count)| (*guid, *count))
            .collect();
        let mut missing_refs: Vec<AssetGuid> = Vec::with_capacity(removed_refs.len());
        for (guid, count) in removed_refs {
            self.refs.remove(&guid);
            missing_refs.push(guid);
            let leaked = self.leaked_refs.entry(guid).or_insert(0);
            *leaked = leaked.saturating_add(count);
        }
        missing_refs.sort_unstable();

        let changes = build_changes(&reload);
        CookedApplyReport {
            generation: self.generation,
            reload,
            changes,
            textures,
            models,
            materials,
            missing_refs,
            backend_applied,
        }
    }

    fn record_failure(&mut self, error: LssmjLoadError) -> LssmjLoadError {
        self.last_error = Some(error.to_string());
        error
    }
}

fn build_changes(reload: &ReloadReport) -> Vec<CookedAssetChange> {
    let mut changes: Vec<CookedAssetChange> = Vec::new();
    for guid in &reload.added {
        changes.push(CookedAssetChange {
            guid: *guid,
            kind: CookedAssetChangeKind::Added,
        });
    }
    for guid in &reload.updated {
        changes.push(CookedAssetChange {
            guid: *guid,
            kind: CookedAssetChangeKind::Updated,
        });
    }
    for guid in &reload.removed {
        changes.push(CookedAssetChange {
            guid: *guid,
            kind: CookedAssetChangeKind::Removed,
        });
    }
    changes.sort_by_key(|change| change.guid);
    changes
}

fn diff_reports(
    old: &CookManifest,
    new: &CookManifest,
    artifacts_verified: usize,
    total_bytes: u64,
) -> ReloadReport {
    let mut added = Vec::new();
    let mut updated = Vec::new();
    let mut removed = Vec::new();
    for entry in new.entries() {
        match old.get(entry.guid) {
            None => added.push(entry.guid),
            Some(previous) if previous != entry => updated.push(entry.guid),
            Some(_) => {}
        }
    }
    for entry in old.entries() {
        if !new.contains_key(entry.guid) {
            removed.push(entry.guid);
        }
    }
    ReloadReport {
        added,
        updated,
        removed,
        artifacts_verified,
        total_bytes,
    }
}
