"""Import, copy, sync, and remove orchestration for CurseForge modpacks."""

from __future__ import annotations

import shutil
from collections.abc import Callable
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from .curseforge import load_instance
from .icons import resolve_instance_icon
from .launcher import (
    DEFAULT_RAM_MB,
    is_minecraft_launcher_running,
    load_state,
    make_profile_key,
    remove_profile,
    save_state,
    upsert_profile,
)
from .loaders import install_loader
from .models import (
    CurseForgeInstance,
    ImportMode,
    ImportOptions,
    ImportResult,
    SyncRecord,
)
from .paths import find_java_executable, safe_folder_name

PRESERVED_USER_PATHS: frozenset[str] = frozenset(
    {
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
    }
)

SKIP_SOURCE_NAMES: frozenset[str] = frozenset(
    {
        ".curseclient",
        "logs",
        "crash-reports",
    }
)


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def _remove_path(path: Path) -> None:
    if path.is_symlink() or path.is_file():
        path.unlink()
    elif path.is_dir():
        shutil.rmtree(path)


def _copy_entry(src: Path, dst: Path) -> None:
    if src.is_dir():
        shutil.copytree(src, dst, symlinks=True)
    else:
        shutil.copy2(src, dst)


def copy_instance_files(src: Path, dst: Path, *, is_sync: bool = False) -> dict[str, int]:
    """Copy modpack files from `src` to `dst`.

    When `is_sync=True`, user data in `PRESERVED_USER_PATHS` inside `dst` is left
    untouched while non-preserved entries (such as `mods/` and `config/`) are
    cleanly refreshed so stale mod JARs never linger.
    """
    src_resolved = src.resolve()
    dst_resolved = dst.resolve()
    if src_resolved == dst_resolved:
        raise ValueError(f"Source and destination directories are identical: {src_resolved}")

    dst.mkdir(parents=True, exist_ok=True)

    stats = {"copied": 0, "removed": 0, "preserved": 0}
    src_names = {
        entry.name for entry in src.iterdir() if entry.name not in SKIP_SOURCE_NAMES
    }

    if is_sync:
        for dst_entry in list(dst.iterdir()):
            if dst_entry.name in PRESERVED_USER_PATHS:
                stats["preserved"] += 1
                continue
            if dst_entry.name in SKIP_SOURCE_NAMES:
                continue
            _remove_path(dst_entry)
            stats["removed"] += 1

        for name in sorted(src_names):
            if name in PRESERVED_USER_PATHS:
                if (dst / name).exists():
                    continue
            _copy_entry(src / name, dst / name)
            stats["copied"] += 1
    else:
        for name in sorted(src_names):
            target = dst / name
            if target.exists() or target.is_symlink():
                _remove_path(target)
            _copy_entry(src / name, target)
            stats["copied"] += 1

    return stats


def _find_record_by_source(
    state: dict[str, SyncRecord], source_dir: Path
) -> SyncRecord | None:
    resolved = str(source_dir.resolve())
    for record in state.values():
        if str(Path(record.source_instance_dir).resolve()) == resolved:
            return record
    return None


def _require_launcher_closed(
    *,
    force: bool,
    dry_run: bool,
    checker: Callable[[], bool],
) -> None:
    if force or dry_run:
        return
    if checker():
        raise RuntimeError(
            "The official Minecraft Launcher appears to be running. "
            "Close it before importing so it does not overwrite launcher_profiles.json, "
            "or re-run with --force."
        )


def import_instance(
    instance: CurseForgeInstance,
    mc_dir: Path,
    options: ImportOptions,
    *,
    cf_instances_dir: Path | None = None,
    loader_installer: Callable[..., tuple[str, bool]] = install_loader,
    icon_resolver: Callable[..., tuple[str | None, str | None]] = resolve_instance_icon,
    launcher_running_checker: Callable[[], bool] = is_minecraft_launcher_running,
) -> ImportResult:
    """Import or update a single CurseForge instance into the official launcher."""
    _require_launcher_closed(
        force=options.force_launcher_running,
        dry_run=options.dry_run,
        checker=launcher_running_checker,
    )

    state = load_state(mc_dir)
    existing_record = _find_record_by_source(state, instance.instance_dir)

    ram_overridden = options.ram_mb is not None
    if options.ram_mb is not None:
        ram_mb = options.ram_mb
    elif instance.allocated_memory_mb is not None:
        ram_mb = instance.allocated_memory_mb
    else:
        ram_mb = DEFAULT_RAM_MB

    if existing_record is not None:
        profile_key = existing_record.profile_key
        profile_name = options.profile_name or existing_record.profile_name
    else:
        profile_key = make_profile_key(instance.name, instance.instance_dir)
        profile_name = options.profile_name or instance.name

    if options.mode == ImportMode.LINK:
        game_dir = instance.instance_dir
    else:
        if options.copy_dest is not None:
            game_dir = options.copy_dest.expanduser().resolve()
        elif existing_record is not None and existing_record.mode == ImportMode.COPY.value:
            game_dir = Path(existing_record.game_dir)
        else:
            game_dir = mc_dir / "instances" / safe_folder_name(instance.name)

    java_path = find_java_executable(mc_dir, cf_instances_dir)
    version_id, loader_installed = loader_installer(
        mc_dir,
        instance.loader,
        java_path=java_path,
        interactive=options.interactive,
        dry_run=options.dry_run,
    )

    changes: list[str] = []
    warnings: list[str] = []

    if existing_record is None:
        changes.append(f"Created profile '{profile_name}' ({options.mode.value} mode)")
    else:
        if existing_record.last_version_id != version_id:
            changes.append(
                f"Updated loader: {existing_record.last_version_id} -> {version_id}"
            )
        if (
            existing_record.pack_file_id is not None
            and instance.pack_file_id is not None
            and existing_record.pack_file_id != instance.pack_file_id
        ):
            changes.append(
                f"Modpack file updated ({existing_record.pack_file_id} -> {instance.pack_file_id})"
            )
        if existing_record.ram_mb != ram_mb:
            changes.append(f"Updated RAM: {existing_record.ram_mb} MB -> {ram_mb} MB")

    if loader_installed:
        verb = "Would install" if options.dry_run else "Installed"
        changes.append(f"{verb} loader {version_id}")

    # Copy files when in copy mode
    if options.mode == ImportMode.COPY:
        is_sync = existing_record is not None and game_dir.is_dir()
        if options.dry_run:
            action = "Would sync" if is_sync else "Would copy"
            changes.append(f"{action} files to {game_dir}")
        else:
            stats = copy_instance_files(instance.instance_dir, game_dir, is_sync=is_sync)
            if is_sync:
                changes.append(
                    f"Synced files to {game_dir} "
                    f"({stats['copied']} copied, {stats['preserved']} user entries preserved)"
                )
            else:
                changes.append(f"Copied files to {game_dir} ({stats['copied']} entries)")

    # Icon resolution
    icon_data_uri: str | None = None
    icon_applied = False
    if options.enable_icon:
        icon_data_uri, icon_warning = icon_resolver(
            instance,
            custom_icon=options.custom_icon,
        )
        if icon_warning:
            warnings.append(icon_warning)
        if icon_data_uri is not None:
            icon_applied = True
            if existing_record is None or not existing_record.icon_enabled:
                changes.append("Applied modpack icon")

    if not options.dry_run:
        upsert_profile(
            mc_dir,
            profile_key=profile_key,
            name=profile_name,
            version_id=version_id,
            game_dir=game_dir,
            ram_mb=ram_mb,
            icon_data_uri=icon_data_uri if options.enable_icon else None,
        )

        record = SyncRecord(
            profile_key=profile_key,
            profile_name=profile_name,
            source_instance_dir=str(instance.instance_dir.resolve()),
            game_dir=str(game_dir),
            mode=options.mode.value,
            mc_version=instance.mc_version,
            loader_type=instance.loader.loader_type.value,
            loader_version=instance.loader.version,
            last_version_id=version_id,
            pack_file_id=instance.pack_file_id,
            ram_mb=ram_mb,
            ram_overridden=ram_overridden,
            icon_enabled=options.enable_icon,
            custom_icon_path=str(options.custom_icon) if options.custom_icon else None,
            synced_at=_utc_now_iso(),
        )
        state[profile_key] = record
        save_state(mc_dir, state)

    if not changes:
        changes.append("Already up to date")

    return ImportResult(
        profile_key=profile_key,
        profile_name=profile_name,
        game_dir=game_dir,
        version_id=version_id,
        mode=options.mode,
        ram_mb=ram_mb,
        icon_applied=icon_applied,
        loader_installed=loader_installed,
        changes=changes,
        warnings=warnings,
    )


def _match_records(
    state: dict[str, SyncRecord], names: list[str] | None
) -> list[SyncRecord]:
    if not names:
        return sorted(state.values(), key=lambda r: r.profile_name.lower())

    matched: list[SyncRecord] = []
    seen: set[str] = set()
    for query in names:
        q = query.strip().lower()
        found = [
            rec
            for rec in state.values()
            if rec.profile_key.lower() == q or rec.profile_name.lower() == q
        ]
        if not found:
            found = [
                rec
                for rec in state.values()
                if q in rec.profile_name.lower() or q in rec.profile_key.lower()
            ]
        if not found:
            raise ValueError(f"No imported profile matching {query!r}.")
        for rec in found:
            if rec.profile_key not in seen:
                matched.append(rec)
                seen.add(rec.profile_key)

    return matched


def sync_profiles(
    mc_dir: Path,
    *,
    names: list[str] | None = None,
    force: bool = False,
    dry_run: bool = False,
    interactive: bool = False,
    cf_instances_dir: Path | None = None,
    loader_installer: Callable[..., tuple[str, bool]] = install_loader,
    icon_resolver: Callable[..., tuple[str | None, str | None]] = resolve_instance_icon,
    launcher_running_checker: Callable[[], bool] = is_minecraft_launcher_running,
) -> list[ImportResult]:
    """Re-sync tracked profiles against their source CurseForge instances."""
    _require_launcher_closed(
        force=force,
        dry_run=dry_run,
        checker=launcher_running_checker,
    )

    state = load_state(mc_dir)
    if not state:
        return []

    targets = _match_records(state, names)
    results: list[ImportResult] = []

    for record in targets:
        source_dir = Path(record.source_instance_dir)
        if not source_dir.is_dir() or not (source_dir / "minecraftinstance.json").is_file():
            results.append(
                ImportResult(
                    profile_key=record.profile_key,
                    profile_name=record.profile_name,
                    game_dir=Path(record.game_dir),
                    version_id=record.last_version_id,
                    mode=ImportMode(record.mode),
                    ram_mb=record.ram_mb,
                    icon_applied=False,
                    loader_installed=False,
                    changes=[],
                    warnings=[
                        f"Source CurseForge instance not found: {source_dir}. "
                        "Skipped (it may have been deleted or moved)."
                    ],
                )
            )
            continue

        instance = load_instance(source_dir)
        custom_icon = Path(record.custom_icon_path) if record.custom_icon_path else None
        options = ImportOptions(
            mode=ImportMode(record.mode),
            ram_mb=record.ram_mb if record.ram_overridden else None,
            enable_icon=record.icon_enabled,
            custom_icon=custom_icon,
            copy_dest=Path(record.game_dir) if record.mode == ImportMode.COPY.value else None,
            profile_name=record.profile_name,
            force_launcher_running=force,
            dry_run=dry_run,
            interactive=interactive,
        )

        result = import_instance(
            instance,
            mc_dir,
            options,
            cf_instances_dir=cf_instances_dir,
            loader_installer=loader_installer,
            icon_resolver=icon_resolver,
            launcher_running_checker=launcher_running_checker,
        )
        results.append(result)

    return results


def remove_imported_profile(
    mc_dir: Path,
    identifier: str,
    *,
    delete_copy: bool = False,
    force: bool = False,
    launcher_running_checker: Callable[[], bool] = is_minecraft_launcher_running,
) -> tuple[SyncRecord, bool]:
    """Remove an imported profile from the launcher and importer state.

    Returns `(removed_record, copy_deleted)`. Never deletes the original
    CurseForge instance directory.
    """
    _require_launcher_closed(
        force=force,
        dry_run=False,
        checker=launcher_running_checker,
    )

    state = load_state(mc_dir)
    matches = _match_records(state, [identifier])
    if len(matches) > 1:
        names = ", ".join(r.profile_name for r in matches)
        raise ValueError(
            f"Identifier {identifier!r} matches multiple profiles: {names}. Be more specific."
        )

    record = matches[0]
    remove_profile(mc_dir, record.profile_key)
    del state[record.profile_key]
    save_state(mc_dir, state)

    deleted_copy = False
    if delete_copy and record.mode == ImportMode.COPY.value:
        src_resolved = Path(record.source_instance_dir).resolve()
        game_resolved = Path(record.game_dir).resolve()
        if game_resolved == src_resolved:
            raise RuntimeError(
                "Refusing to delete game directory because it matches the CurseForge source."
            )
        if game_resolved.is_dir():
            shutil.rmtree(game_resolved)
            deleted_copy = True

    return record, deleted_copy


def has_pending_update(instance: CurseForgeInstance, record: SyncRecord) -> bool:
    """Return True if the CurseForge instance differs from the synced record."""
    if instance.mc_version != record.mc_version:
        return True
    if instance.loader.loader_type.value != record.loader_type:
        return True
    if instance.loader.version != record.loader_version:
        return True
    if (
        instance.pack_file_id is not None
        and record.pack_file_id is not None
        and instance.pack_file_id != record.pack_file_id
    ):
        return True
    return False
