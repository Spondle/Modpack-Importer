//! Import, copy, sync, and safe removal orchestration for CurseForge modpacks.

use crate::curseforge::{load_instance, INSTANCE_JSON_NAME};
use crate::icons::{download_bytes as icon_download_bytes, resolve_instance_icon};
use crate::launcher::{
    is_minecraft_launcher_running, load_state, make_profile_key, remove_profile, save_state,
    upsert_profile, IconUpdate, DEFAULT_RAM_MB,
};
use crate::loaders::install_loader;
use crate::models::{
    CurseForgeInstance, ImportMode, ImportOptions, ImportResult, ModLoaderInfo, SyncRecord,
};
use crate::paths::{find_java_executable, resolve_path, safe_folder_name};
use chrono::Utc;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const PRESERVED_USER_PATHS: &[&str] = &[
    "saves",
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
    "servers.dat_old",
    "screenshots",
    "logs",
    "crash-reports",
    "journeymap",
    "xaero",
    "XaeroWaypoints",
    "XaeroWorldMap",
    "schematics",
    "blueprints",
    "usercache.json",
    "usernamecache.json",
    "hotbar.nbt",
    "local",
    "replay_recordings",
];

pub const SKIP_SOURCE_NAMES: &[&str] = &[".curseclient", "logs", "crash-reports"];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CopyStats {
    pub copied: usize,
    pub removed: usize,
    pub preserved: usize,
}

fn utc_now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn is_preserved(name: &str) -> bool {
    PRESERVED_USER_PATHS.contains(&name)
}

fn is_skipped(name: &str) -> bool {
    SKIP_SOURCE_NAMES.contains(&name)
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)
            .map_err(|e| format!("Failed to remove file {}: {e}", path.display()))
    } else {
        fs::remove_dir_all(path)
            .map_err(|e| format!("Failed to remove directory {}: {e}", path.display()))
    }
}

fn copy_entry(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("Failed to inspect {}: {e}", src.display()))?;

    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)
            .map_err(|e| format!("Failed to read symlink {}: {e}", src.display()))?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, dst)
                .map_err(|e| format!("Failed to create symlink {}: {e}", dst.display()))?;
            return Ok(());
        }
        #[cfg(windows)]
        {
            if target.is_dir() {
                std::os::windows::fs::symlink_dir(&target, dst)
                    .map_err(|e| format!("Failed to create symlink {}: {e}", dst.display()))?;
            } else {
                std::os::windows::fs::symlink_file(&target, dst)
                    .map_err(|e| format!("Failed to create symlink {}: {e}", dst.display()))?;
            }
            return Ok(());
        }
    }

    if meta.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|e| format!("Failed to create directory {}: {e}", dst.display()))?;
        let entries = fs::read_dir(src)
            .map_err(|e| format!("Failed to read directory {}: {e}", src.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read dir entry: {e}"))?;
            copy_entry(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
        }
        fs::copy(src, dst)
            .map_err(|e| format!("Failed to copy {} to {}: {e}", src.display(), dst.display()))?;
        Ok(())
    }
}

/// Copy modpack files from `src` to `dst`.
///
/// When `is_sync` is true, user data in `PRESERVED_USER_PATHS` inside `dst` is
/// left untouched while non-preserved entries (such as `mods/` and `config/`)
/// are cleanly refreshed so stale mod JARs never linger.
pub fn copy_instance_files(src: &Path, dst: &Path, is_sync: bool) -> Result<CopyStats, String> {
    let src_resolved = resolve_path(src);
    let dst_resolved = resolve_path(dst);
    if src_resolved == dst_resolved {
        return Err(format!(
            "Source and destination directories are identical: {}",
            src_resolved.display()
        ));
    }

    fs::create_dir_all(dst)
        .map_err(|e| format!("Failed to create directory {}: {e}", dst.display()))?;

    let mut stats = CopyStats::default();
    let mut src_names = BTreeSet::new();
    let src_entries = fs::read_dir(src)
        .map_err(|e| format!("Failed to read source directory {}: {e}", src.display()))?;
    for entry in src_entries {
        let entry = entry.map_err(|e| format!("Failed to read source entry: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_skipped(&name) {
            src_names.insert(name);
        }
    }

    if is_sync {
        let dst_entries: Vec<_> = fs::read_dir(dst)
            .map_err(|e| format!("Failed to read destination directory {}: {e}", dst.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to read destination entry: {e}"))?;

        for dst_entry in dst_entries {
            let name = dst_entry.file_name().to_string_lossy().into_owned();
            if is_preserved(&name) {
                stats.preserved += 1;
                continue;
            }
            if is_skipped(&name) {
                continue;
            }
            remove_path(&dst_entry.path())?;
            stats.removed += 1;
        }

        for name in src_names {
            if is_preserved(&name) && dst.join(&name).exists() {
                continue;
            }
            copy_entry(&src.join(&name), &dst.join(&name))?;
            stats.copied += 1;
        }
    } else {
        for name in src_names {
            let target = dst.join(&name);
            if fs::symlink_metadata(&target).is_ok() {
                remove_path(&target)?;
            }
            copy_entry(&src.join(&name), &target)?;
            stats.copied += 1;
        }
    }

    Ok(stats)
}

fn find_record_by_source<'a>(
    state: &'a HashMap<String, SyncRecord>,
    source_dir: &Path,
) -> Option<&'a SyncRecord> {
    let resolved = resolve_path(source_dir);
    state
        .values()
        .find(|rec| resolve_path(Path::new(&rec.source_instance_dir)) == resolved)
}

fn require_launcher_closed(
    force: bool,
    dry_run: bool,
    checker: &dyn Fn() -> bool,
) -> Result<(), String> {
    if force || dry_run {
        return Ok(());
    }
    if checker() {
        return Err(
            "The official Minecraft Launcher appears to be running. \
             Close it before importing so it does not overwrite launcher_profiles.json, \
             or re-run with --force."
                .to_string(),
        );
    }
    Ok(())
}

pub type LoaderInstallerFn<'a> =
    &'a dyn Fn(&Path, &ModLoaderInfo, Option<&Path>, bool, bool) -> Result<(String, bool), String>;

pub type IconResolverFn<'a> = &'a dyn Fn(
    &CurseForgeInstance,
    Option<&Path>,
) -> Result<(Option<String>, Option<String>), String>;

pub fn import_instance(
    instance: &CurseForgeInstance,
    mc_dir: &Path,
    options: &ImportOptions,
    cf_instances_dir: Option<&Path>,
) -> Result<ImportResult, String> {
    let loader_fn = |mc: &Path, loader: &ModLoaderInfo, java: Option<&Path>, inter: bool, dry: bool| {
        install_loader(mc, loader, java, inter, dry)
    };
    let icon_fn = |inst: &CurseForgeInstance, custom: Option<&Path>| {
        resolve_instance_icon(inst, custom, &icon_download_bytes)
    };
    import_instance_with(
        instance,
        mc_dir,
        options,
        cf_instances_dir,
        &loader_fn,
        &icon_fn,
        &is_minecraft_launcher_running,
    )
}

pub fn import_instance_with(
    instance: &CurseForgeInstance,
    mc_dir: &Path,
    options: &ImportOptions,
    cf_instances_dir: Option<&Path>,
    loader_installer: LoaderInstallerFn<'_>,
    icon_resolver: IconResolverFn<'_>,
    launcher_running_checker: &dyn Fn() -> bool,
) -> Result<ImportResult, String> {
    require_launcher_closed(
        options.force_launcher_running,
        options.dry_run,
        launcher_running_checker,
    )?;

    let mut state = load_state(mc_dir)?;
    let existing_record = find_record_by_source(&state, &instance.instance_dir).cloned();

    let ram_overridden = options.ram_mb.is_some();
    let ram_mb = options
        .ram_mb
        .or(instance.allocated_memory_mb)
        .unwrap_or(DEFAULT_RAM_MB);

    let (profile_key, profile_name) = match &existing_record {
        Some(rec) => (
            rec.profile_key.clone(),
            options
                .profile_name
                .clone()
                .unwrap_or_else(|| rec.profile_name.clone()),
        ),
        None => (
            make_profile_key(&instance.name, &instance.instance_dir),
            options
                .profile_name
                .clone()
                .unwrap_or_else(|| instance.name.clone()),
        ),
    };

    let game_dir = match options.mode {
        ImportMode::Link => instance.instance_dir.clone(),
        ImportMode::Copy => {
            if let Some(dest) = &options.copy_dest {
                resolve_path(dest)
            } else if let Some(rec) = existing_record
                .as_ref()
                .filter(|r| r.mode == ImportMode::Copy.as_str())
            {
                PathBuf::from(&rec.game_dir)
            } else {
                mc_dir.join("instances").join(safe_folder_name(&instance.name))
            }
        }
    };

    let java_path = find_java_executable(Some(mc_dir), cf_instances_dir);
    let (version_id, loader_installed) = loader_installer(
        mc_dir,
        &instance.loader,
        java_path.as_deref(),
        options.interactive,
        options.dry_run,
    )?;

    let mut changes = Vec::new();
    let mut warnings = Vec::new();

    match &existing_record {
        None => changes.push(format!(
            "Created profile '{profile_name}' ({} mode)",
            options.mode.as_str()
        )),
        Some(rec) => {
            if rec.last_version_id != version_id {
                changes.push(format!(
                    "Updated loader: {} -> {version_id}",
                    rec.last_version_id
                ));
            }
            if let (Some(old_id), Some(new_id)) = (rec.pack_file_id, instance.pack_file_id) {
                if old_id != new_id {
                    changes.push(format!("Modpack file updated ({old_id} -> {new_id})"));
                }
            }
            if rec.ram_mb != ram_mb {
                changes.push(format!("Updated RAM: {} MB -> {ram_mb} MB", rec.ram_mb));
            }
        }
    }

    if loader_installed {
        let verb = if options.dry_run {
            "Would install"
        } else {
            "Installed"
        };
        changes.push(format!("{verb} loader {version_id}"));
    }

    if options.mode == ImportMode::Copy {
        let is_sync = existing_record.is_some() && game_dir.is_dir();
        if options.dry_run {
            let action = if is_sync { "Would sync" } else { "Would copy" };
            changes.push(format!("{action} files to {}", game_dir.display()));
        } else {
            let stats = copy_instance_files(&instance.instance_dir, &game_dir, is_sync)?;
            if is_sync {
                changes.push(format!(
                    "Synced files to {} ({} copied, {} user entries preserved)",
                    game_dir.display(),
                    stats.copied,
                    stats.preserved
                ));
            } else {
                changes.push(format!(
                    "Copied files to {} ({} entries)",
                    game_dir.display(),
                    stats.copied
                ));
            }
        }
    }

    let mut icon_data_uri = None;
    let mut icon_applied = false;
    if options.enable_icon {
        let (uri, warn) = icon_resolver(instance, options.custom_icon.as_deref())?;
        if let Some(w) = warn {
            warnings.push(w);
        }
        if let Some(u) = uri {
            icon_applied = true;
            if existing_record
                .as_ref()
                .map(|r| !r.icon_enabled)
                .unwrap_or(true)
            {
                changes.push("Applied modpack icon".to_string());
            }
            icon_data_uri = Some(u);
        }
    }

    if !options.dry_run {
        let icon_update = if !options.enable_icon {
            IconUpdate::Remove
        } else if let Some(uri) = icon_data_uri.as_deref() {
            IconUpdate::Set(uri)
        } else {
            IconUpdate::Keep
        };
        upsert_profile(
            mc_dir,
            &profile_key,
            &profile_name,
            &version_id,
            &game_dir,
            ram_mb,
            icon_update,
        )?;

        let record = SyncRecord {
            profile_key: profile_key.clone(),
            profile_name: profile_name.clone(),
            source_instance_dir: resolve_path(&instance.instance_dir)
                .to_string_lossy()
                .into_owned(),
            game_dir: game_dir.to_string_lossy().into_owned(),
            mode: options.mode.as_str().to_string(),
            mc_version: instance.mc_version.clone(),
            loader_type: instance.loader.loader_type.as_str().to_string(),
            loader_version: instance.loader.version.clone(),
            last_version_id: version_id.clone(),
            pack_file_id: instance.pack_file_id,
            ram_mb,
            ram_overridden,
            icon_enabled: options.enable_icon,
            custom_icon_path: options
                .custom_icon
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            synced_at: utc_now_iso(),
        };
        state.insert(profile_key.clone(), record);
        save_state(mc_dir, &state)?;
    }

    if changes.is_empty() {
        changes.push("Already up to date".to_string());
    }

    Ok(ImportResult {
        profile_key,
        profile_name,
        game_dir,
        version_id,
        mode: options.mode,
        ram_mb,
        icon_applied,
        loader_installed,
        changes,
        warnings,
    })
}

fn match_records(state: &HashMap<String, SyncRecord>, names: &[String]) -> Result<Vec<SyncRecord>, String> {
    if names.is_empty() {
        let mut all: Vec<SyncRecord> = state.values().cloned().collect();
        all.sort_by_key(|r| r.profile_name.to_ascii_lowercase());
        return Ok(all);
    }

    let mut matched = Vec::new();
    let mut seen = HashSet::new();

    for query in names {
        let q = query.trim().to_ascii_lowercase();
        let exact: Vec<&SyncRecord> = state
            .values()
            .filter(|r| {
                r.profile_key.to_ascii_lowercase() == q || r.profile_name.to_ascii_lowercase() == q
            })
            .collect();
        let found: Vec<&SyncRecord> = if !exact.is_empty() {
            exact
        } else {
            state
                .values()
                .filter(|r| {
                    r.profile_name.to_ascii_lowercase().contains(&q)
                        || r.profile_key.to_ascii_lowercase().contains(&q)
                })
                .collect()
        };

        if found.is_empty() {
            return Err(format!("No imported profile matching {query:?}."));
        }
        for rec in found {
            if seen.insert(rec.profile_key.clone()) {
                matched.push(rec.clone());
            }
        }
    }

    Ok(matched)
}

pub fn sync_profiles(
    mc_dir: &Path,
    names: &[String],
    force: bool,
    dry_run: bool,
    interactive: bool,
    cf_instances_dir: Option<&Path>,
) -> Result<Vec<ImportResult>, String> {
    let loader_fn = |mc: &Path, loader: &ModLoaderInfo, java: Option<&Path>, inter: bool, dry: bool| {
        install_loader(mc, loader, java, inter, dry)
    };
    let icon_fn = |inst: &CurseForgeInstance, custom: Option<&Path>| {
        resolve_instance_icon(inst, custom, &icon_download_bytes)
    };
    sync_profiles_with(
        mc_dir,
        names,
        force,
        dry_run,
        interactive,
        cf_instances_dir,
        &loader_fn,
        &icon_fn,
        &is_minecraft_launcher_running,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn sync_profiles_with(
    mc_dir: &Path,
    names: &[String],
    force: bool,
    dry_run: bool,
    interactive: bool,
    cf_instances_dir: Option<&Path>,
    loader_installer: LoaderInstallerFn<'_>,
    icon_resolver: IconResolverFn<'_>,
    launcher_running_checker: &dyn Fn() -> bool,
) -> Result<Vec<ImportResult>, String> {
    require_launcher_closed(force, dry_run, launcher_running_checker)?;

    let state = load_state(mc_dir)?;
    if state.is_empty() {
        return Ok(Vec::new());
    }

    let targets = match_records(&state, names)?;
    let mut results = Vec::new();

    for record in targets {
        let source_dir = PathBuf::from(&record.source_instance_dir);
        if !source_dir.is_dir() || !source_dir.join(INSTANCE_JSON_NAME).is_file() {
            let mode = ImportMode::from_str_name(&record.mode).unwrap_or(ImportMode::Link);
            results.push(ImportResult {
                profile_key: record.profile_key,
                profile_name: record.profile_name,
                game_dir: PathBuf::from(&record.game_dir),
                version_id: record.last_version_id,
                mode,
                ram_mb: record.ram_mb,
                icon_applied: false,
                loader_installed: false,
                changes: Vec::new(),
                warnings: vec![format!(
                    "Source CurseForge instance not found: {}. Skipped (it may have been deleted or moved).",
                    source_dir.display()
                )],
            });
            continue;
        }

        let instance = load_instance(&source_dir)?;
        let mode = ImportMode::from_str_name(&record.mode)?;
        let options = ImportOptions {
            mode,
            ram_mb: if record.ram_overridden {
                Some(record.ram_mb)
            } else {
                None
            },
            enable_icon: record.icon_enabled,
            custom_icon: record.custom_icon_path.as_ref().map(PathBuf::from),
            copy_dest: if mode == ImportMode::Copy {
                Some(PathBuf::from(&record.game_dir))
            } else {
                None
            },
            profile_name: Some(record.profile_name),
            force_launcher_running: force,
            dry_run,
            interactive,
        };

        results.push(import_instance_with(
            &instance,
            mc_dir,
            &options,
            cf_instances_dir,
            loader_installer,
            icon_resolver,
            launcher_running_checker,
        )?);
    }

    Ok(results)
}

pub fn remove_imported_profile(
    mc_dir: &Path,
    identifier: &str,
    delete_copy: bool,
    force: bool,
) -> Result<(SyncRecord, bool), String> {
    remove_imported_profile_with(
        mc_dir,
        identifier,
        delete_copy,
        force,
        &is_minecraft_launcher_running,
    )
}

pub fn remove_imported_profile_with(
    mc_dir: &Path,
    identifier: &str,
    delete_copy: bool,
    force: bool,
    launcher_running_checker: &dyn Fn() -> bool,
) -> Result<(SyncRecord, bool), String> {
    require_launcher_closed(force, false, launcher_running_checker)?;

    let mut state = load_state(mc_dir)?;
    let matches = match_records(&state, &[identifier.to_string()])?;
    if matches.len() > 1 {
        let names: Vec<String> = matches.iter().map(|r| r.profile_name.clone()).collect();
        return Err(format!(
            "Identifier {identifier:?} matches multiple profiles: {}. Be more specific.",
            names.join(", ")
        ));
    }

    let record = matches[0].clone();
    remove_profile(mc_dir, &record.profile_key)?;
    state.remove(&record.profile_key);
    save_state(mc_dir, &state)?;

    let mut deleted_copy = false;
    if delete_copy && record.mode == ImportMode::Copy.as_str() {
        let src_resolved = resolve_path(Path::new(&record.source_instance_dir));
        let game_resolved = resolve_path(Path::new(&record.game_dir));
        if game_resolved == src_resolved {
            return Err(
                "Refusing to delete game directory because it matches the CurseForge source."
                    .to_string(),
            );
        }
        if game_resolved.is_dir() {
            fs::remove_dir_all(&game_resolved)
                .map_err(|e| format!("Failed to delete {}: {e}", game_resolved.display()))?;
            deleted_copy = true;
        }
    }

    Ok((record, deleted_copy))
}

pub fn has_pending_update(instance: &CurseForgeInstance, record: &SyncRecord) -> bool {
    if instance.mc_version != record.mc_version {
        return true;
    }
    if instance.loader.loader_type.as_str() != record.loader_type {
        return true;
    }
    if instance.loader.version != record.loader_version {
        return true;
    }
    if let (Some(inst_id), Some(rec_id)) = (instance.pack_file_id, record.pack_file_id) {
        if inst_id != rec_id {
            return true;
        }
    }
    false
}
