"""Tests for import, copy, idempotent sync, and safe removal."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from modpack_importer.curseforge import load_instance
from modpack_importer.launcher import load_state, read_launcher_profiles
from modpack_importer.models import ImportMode, ImportOptions
from modpack_importer.sync import (
    copy_instance_files,
    has_pending_update,
    import_instance,
    remove_imported_profile,
    sync_profiles,
)


def _create_cf_pack(
    root: Path,
    *,
    name: str = "My Pack",
    mc_version: str = "1.21.1",
    loader_type: int = 6,
    loader_name: str = "neoforge-21.1.70",
    loader_version: str = "21.1.70",
    memory_mb: int = 6144,
    file_id: int = 1001,
    mods: list[str] | None = None,
) -> Path:
    pack_dir = root / name
    pack_dir.mkdir(parents=True, exist_ok=True)
    mods_dir = pack_dir / "mods"
    mods_dir.mkdir(exist_ok=True)
    for mod in mods or ["sodium-1.0.jar"]:
        (mods_dir / mod).write_text("moddata", encoding="utf-8")

    (pack_dir / "config").mkdir(exist_ok=True)
    (pack_dir / "config" / "pack.toml").write_text("v = 1\n", encoding="utf-8")

    manifest = {
        "name": name,
        "gameVersion": mc_version,
        "baseModLoader": {
            "name": loader_name,
            "type": loader_type,
            "forgeVersion": loader_version,
            "minecraftVersion": mc_version,
        },
        "overrideMemory": True,
        "allocatedMemory": memory_mb,
        "installedModpack": {
            "addonID": 12345,
            "thumbnailUrl": "https://example.com/icon.png",
            "installedFile": {"id": file_id, "displayName": f"{name}.zip"},
        },
    }
    (pack_dir / "minecraftinstance.json").write_text(json.dumps(manifest), encoding="utf-8")
    return pack_dir


def test_import_link_and_sync_loader_upgrade(tmp_path: Path) -> None:
    cf_root = tmp_path / "cf"
    mc_dir = tmp_path / ".minecraft"
    pack_dir = _create_cf_pack(cf_root, loader_name="neoforge-21.1.70", loader_version="21.1.70")
    inst = load_instance(pack_dir)

    installed_versions: list[str] = []

    def fake_loader(_mc, loader, **_kwargs):
        vid = f"neoforge-{loader.version}"
        installed_versions.append(vid)
        return vid, True

    result = import_instance(
        inst,
        mc_dir,
        ImportOptions(mode=ImportMode.LINK, enable_icon=True),
        loader_installer=fake_loader,
        icon_resolver=lambda _i, custom_icon=None: ("data:image/png;base64,ICON", None),
        launcher_running_checker=lambda: False,
    )

    assert result.mode == ImportMode.LINK
    assert result.game_dir == pack_dir.resolve()
    assert result.version_id == "neoforge-21.1.70"
    assert result.ram_mb == 6144
    assert result.icon_applied is True

    profiles = read_launcher_profiles(mc_dir)["profiles"]
    assert profiles[result.profile_key]["gameDir"] == str(pack_dir.resolve())
    assert profiles[result.profile_key]["icon"] == "data:image/png;base64,ICON"

    # Simulate CurseForge updating the pack to neoforge-21.1.95
    _create_cf_pack(
        cf_root,
        loader_name="neoforge-21.1.95",
        loader_version="21.1.95",
        file_id=1002,
    )
    updated_inst = load_instance(pack_dir)
    state_rec = load_state(mc_dir)[result.profile_key]
    assert has_pending_update(updated_inst, state_rec) is True

    sync_results = sync_profiles(
        mc_dir,
        loader_installer=fake_loader,
        icon_resolver=lambda _i, custom_icon=None: ("data:image/png;base64,ICON2", None),
        launcher_running_checker=lambda: False,
    )
    assert len(sync_results) == 1
    assert sync_results[0].version_id == "neoforge-21.1.95"
    assert any("neoforge-21.1.70 -> neoforge-21.1.95" in c for c in sync_results[0].changes)
    assert read_launcher_profiles(mc_dir)["profiles"][result.profile_key]["lastVersionId"] == "neoforge-21.1.95"
    assert installed_versions == ["neoforge-21.1.70", "neoforge-21.1.95"]


def test_copy_mode_sync_preserves_user_data_and_removes_stale_mods(tmp_path: Path) -> None:
    cf_root = tmp_path / "cf"
    mc_dir = tmp_path / ".minecraft"
    pack_dir = _create_cf_pack(cf_root, mods=["old-mod-1.0.jar", "shared-1.0.jar"])
    inst = load_instance(pack_dir)

    result = import_instance(
        inst,
        mc_dir,
        ImportOptions(mode=ImportMode.COPY, enable_icon=False),
        loader_installer=lambda _m, l, **_k: (f"neoforge-{l.version}", False),
        launcher_running_checker=lambda: False,
    )
    copy_dir = result.game_dir
    assert copy_dir == mc_dir / "instances" / "My Pack"
    assert (copy_dir / "mods" / "old-mod-1.0.jar").is_file()

    # Player creates world, tweaks options, adds server & screenshot & journeymap
    (copy_dir / "saves" / "MyWorld").mkdir(parents=True)
    (copy_dir / "saves" / "MyWorld" / "level.dat").write_text("WORLD", encoding="utf-8")
    (copy_dir / "options.txt").write_text("fov:90\n", encoding="utf-8")
    (copy_dir / "servers.dat").write_text("SERVERS", encoding="utf-8")
    (copy_dir / "screenshots").mkdir()
    (copy_dir / "screenshots" / "shot.png").write_text("IMG", encoding="utf-8")
    (copy_dir / "journeymap").mkdir()
    (copy_dir / "journeymap" / "data.json").write_text("{}", encoding="utf-8")

    # CurseForge pack updates: removes old-mod-1.0.jar, adds new-mod-2.0.jar, updates config
    (pack_dir / "mods" / "old-mod-1.0.jar").unlink()
    (pack_dir / "mods" / "new-mod-2.0.jar").write_text("newmod", encoding="utf-8")
    (pack_dir / "config" / "pack.toml").write_text("v = 2\n", encoding="utf-8")

    sync_profiles(
        mc_dir,
        loader_installer=lambda _m, l, **_k: (f"neoforge-{l.version}", False),
        launcher_running_checker=lambda: False,
    )

    # Mods & config cleanly refreshed (no stale duplicate jar!)
    assert not (copy_dir / "mods" / "old-mod-1.0.jar").exists()
    assert (copy_dir / "mods" / "new-mod-2.0.jar").is_file()
    assert (copy_dir / "config" / "pack.toml").read_text(encoding="utf-8") == "v = 2\n"

    # All user data strictly preserved!
    assert (copy_dir / "saves" / "MyWorld" / "level.dat").read_text(encoding="utf-8") == "WORLD"
    assert (copy_dir / "options.txt").read_text(encoding="utf-8") == "fov:90\n"
    assert (copy_dir / "servers.dat").read_text(encoding="utf-8") == "SERVERS"
    assert (copy_dir / "screenshots" / "shot.png").read_text(encoding="utf-8") == "IMG"
    assert (copy_dir / "journeymap" / "data.json").read_text(encoding="utf-8") == "{}"


def test_import_blocked_when_launcher_running(tmp_path: Path) -> None:
    pack_dir = _create_cf_pack(tmp_path / "cf")
    inst = load_instance(pack_dir)
    with pytest.raises(RuntimeError, match="appears to be running"):
        import_instance(
            inst,
            tmp_path / ".minecraft",
            ImportOptions(),
            launcher_running_checker=lambda: True,
        )


def test_remove_delete_copy_never_deletes_source(tmp_path: Path) -> None:
    cf_root = tmp_path / "cf"
    mc_dir = tmp_path / ".minecraft"
    pack_dir = _create_cf_pack(cf_root, name="CopyPack")
    inst = load_instance(pack_dir)

    res = import_instance(
        inst,
        mc_dir,
        ImportOptions(mode=ImportMode.COPY, enable_icon=False),
        loader_installer=lambda _m, l, **_k: (f"neoforge-{l.version}", False),
        launcher_running_checker=lambda: False,
    )
    copy_dir = res.game_dir
    assert copy_dir.is_dir()

    _, deleted = remove_imported_profile(
        mc_dir,
        "CopyPack",
        delete_copy=True,
        launcher_running_checker=lambda: False,
    )
    assert deleted is True
    assert not copy_dir.exists()
    assert pack_dir.is_dir()
    assert res.profile_key not in read_launcher_profiles(mc_dir)["profiles"]
    assert res.profile_key not in load_state(mc_dir)


def test_copy_instance_files_skips_curseclient_and_rejects_same_dir(tmp_path: Path) -> None:
    src = tmp_path / "src"
    src.mkdir()
    (src / ".curseclient").write_text("internal", encoding="utf-8")
    (src / "mods").mkdir()
    (src / "mods" / "a.jar").write_text("a", encoding="utf-8")

    dst = tmp_path / "dst"
    copy_instance_files(src, dst)
    assert not (dst / ".curseclient").exists()
    assert (dst / "mods" / "a.jar").is_file()

    with pytest.raises(ValueError, match="identical"):
        copy_instance_files(src, src)
