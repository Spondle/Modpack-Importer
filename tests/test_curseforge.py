"""Tests for CurseForge `minecraftinstance.json` parsing and discovery."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from modpack_importer.curseforge import discover_instances, load_instance, parse_loader
from modpack_importer.models import LoaderType


def _write_instance(instance_dir: Path, payload: dict) -> Path:
    instance_dir.mkdir(parents=True, exist_ok=True)
    (instance_dir / "minecraftinstance.json").write_text(
        json.dumps(payload), encoding="utf-8"
    )
    return instance_dir


def test_parse_loader_all_types() -> None:
    forge = parse_loader({"name": "forge-47.3.0", "type": 1, "forgeVersion": "47.3.0"}, "1.20.1")
    assert forge.loader_type == LoaderType.FORGE
    assert forge.version == "47.3.0"
    assert forge.mc_version == "1.20.1"

    # Must classify neoforge before forge!
    neoforge = parse_loader(
        {"name": "neoforge-21.1.72", "type": 6, "forgeVersion": "21.1.72"}, "1.21.1"
    )
    assert neoforge.loader_type == LoaderType.NEOFORGE
    assert neoforge.version == "21.1.72"

    # Legacy NeoForge 1.20.1 without explicit type
    nf_legacy = parse_loader({"name": "neoforge-47.1.106"}, "1.20.1")
    assert nf_legacy.loader_type == LoaderType.NEOFORGE
    assert nf_legacy.version == "47.1.106"

    fabric = parse_loader({"name": "fabric-0.16.5-1.21.1", "type": 4}, "1.21.1")
    assert fabric.loader_type == LoaderType.FABRIC
    assert fabric.version == "0.16.5-1.21.1"

    quilt = parse_loader({"name": "quilt-0.26.4", "type": 5, "forgeVersion": "0.26.4"}, "1.21")
    assert quilt.loader_type == LoaderType.QUILT
    assert quilt.version == "0.26.4"

    vanilla = parse_loader(None, "1.21.4")
    assert vanilla.loader_type == LoaderType.VANILLA
    assert vanilla.version == ""
    assert vanilla.mc_version == "1.21.4"


def test_parse_loader_unsupported_raises() -> None:
    with pytest.raises(ValueError, match="Unsupported mod loader"):
        parse_loader({"name": "liteloader-1.12.2", "type": 3}, "1.12.2")


def test_load_instance_full_metadata(tmp_path: Path) -> None:
    inst_dir = _write_instance(
        tmp_path / "ATM10",
        {
            "name": "All the Mods 10",
            "gameVersion": "1.21.1",
            "baseModLoader": {
                "name": "neoforge-21.1.72",
                "type": 6,
                "forgeVersion": "21.1.72",
                "minecraftVersion": "1.21.1",
            },
            "overrideMemory": True,
            "allocatedMemory": 8192,
            "profileImagePath": "icon.png",
            "installedModpack": {
                "addonID": 925200,
                "thumbnailUrl": "https://mediafilez.forgecdn.net/avatars/atm10.png",
                "installedFile": {
                    "id": 555001,
                    "displayName": "ATM10-1.0.0.zip",
                },
            },
        },
    )

    inst = load_instance(inst_dir)
    assert inst.name == "All the Mods 10"
    assert inst.mc_version == "1.21.1"
    assert inst.loader.loader_type == LoaderType.NEOFORGE
    assert inst.loader.version == "21.1.72"
    assert inst.allocated_memory_mb == 8192
    assert inst.thumbnail_url == "https://mediafilez.forgecdn.net/avatars/atm10.png"
    assert inst.profile_image_path == inst_dir.resolve() / "icon.png"
    assert inst.pack_id == 925200
    assert inst.pack_file_id == 555001
    assert inst.pack_version_name == "ATM10-1.0.0.zip"


def test_load_instance_override_memory_false(tmp_path: Path) -> None:
    inst_dir = _write_instance(
        tmp_path / "Pack",
        {
            "name": "Pack",
            "gameVersion": "1.20.1",
            "baseModLoader": None,
            "overrideMemory": False,
            "allocatedMemory": 6144,
        },
    )
    inst = load_instance(inst_dir)
    assert inst.allocated_memory_mb is None


def test_discover_instances_skips_corrupt_and_sorts(tmp_path: Path) -> None:
    _write_instance(
        tmp_path / "Zeta",
        {"name": "Zeta Pack", "gameVersion": "1.21.1", "baseModLoader": None},
    )
    _write_instance(
        tmp_path / "Alpha",
        {"name": "Alpha Pack", "gameVersion": "1.20.1", "baseModLoader": None},
    )
    corrupt = tmp_path / "Corrupt"
    corrupt.mkdir()
    (corrupt / "minecraftinstance.json").write_text("{not valid json", encoding="utf-8")
    (tmp_path / "EmptyDir").mkdir()

    found = discover_instances(tmp_path)
    assert [i.name for i in found] == ["Alpha Pack", "Zeta Pack"]


def test_discover_instances_missing_dir(tmp_path: Path) -> None:
    assert discover_instances(tmp_path / "does-not-exist") == []
