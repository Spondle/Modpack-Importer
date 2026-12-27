"""Parser for locally installed CurseForge Minecraft instances."""

from __future__ import annotations

import json
import logging
from pathlib import Path
from typing import Any

from .models import CurseForgeInstance, LoaderType, ModLoaderInfo

logger = logging.getLogger(__name__)

INSTANCE_JSON_NAME = "minecraftinstance.json"


def _strip_mc_prefix(version: str, mc_version: str) -> str:
    prefix = f"{mc_version}-"
    if mc_version and version.startswith(prefix):
        return version[len(prefix) :]
    return version


def parse_loader(base_mod_loader: dict[str, Any] | None, mc_version: str) -> ModLoaderInfo:
    """Parse CurseForge's `baseModLoader` block into a normalized ModLoaderInfo."""
    if not base_mod_loader:
        return ModLoaderInfo(
            loader_type=LoaderType.VANILLA,
            version="",
            mc_version=mc_version,
            raw_name="",
        )

    raw_name = str(base_mod_loader.get("name") or "").strip()
    lower = raw_name.lower()
    cf_type = base_mod_loader.get("type")

    # Check NeoForge BEFORE Forge because "forge" is a substring of "neoforge".
    if lower.startswith("neoforge") or cf_type == 6:
        loader_type = LoaderType.NEOFORGE
        prefix = "neoforge-"
    elif lower.startswith("forge") or cf_type == 1:
        loader_type = LoaderType.FORGE
        prefix = "forge-"
    elif lower.startswith("fabric") or cf_type == 4:
        loader_type = LoaderType.FABRIC
        prefix = "fabric-"
    elif lower.startswith("quilt") or cf_type == 5:
        loader_type = LoaderType.QUILT
        prefix = "quilt-"
    else:
        raise ValueError(
            f"Unsupported mod loader in CurseForge instance: name={raw_name!r}, type={cf_type!r}"
        )

    effective_mc = str(base_mod_loader.get("minecraftVersion") or mc_version or "").strip()

    raw_version = base_mod_loader.get("forgeVersion")
    if raw_version:
        version = str(raw_version).strip()
    elif lower.startswith(prefix):
        version = raw_name[len(prefix) :].strip()
    else:
        version = raw_name

    version = _strip_mc_prefix(version, effective_mc)

    return ModLoaderInfo(
        loader_type=loader_type,
        version=version,
        mc_version=effective_mc,
        raw_name=raw_name,
    )


def _read_json_file(path: Path) -> dict[str, Any]:
    text = path.read_text(encoding="utf-8-sig")
    data = json.loads(text)
    if not isinstance(data, dict):
        raise ValueError(f"Expected JSON object in {path}")
    return data


def load_instance(instance_dir: Path) -> CurseForgeInstance:
    """Load metadata from a single CurseForge instance directory."""
    resolved_dir = instance_dir.resolve()
    json_path = resolved_dir / INSTANCE_JSON_NAME
    if not json_path.is_file():
        raise FileNotFoundError(f"No {INSTANCE_JSON_NAME} found in {resolved_dir}")

    data = _read_json_file(json_path)

    name = str(data.get("name") or resolved_dir.name).strip() or resolved_dir.name
    mc_version = str(data.get("gameVersion") or "").strip()
    base_mod_loader = data.get("baseModLoader")
    if base_mod_loader is not None and not isinstance(base_mod_loader, dict):
        base_mod_loader = None

    loader = parse_loader(base_mod_loader, mc_version)
    if not mc_version:
        mc_version = loader.mc_version

    # Memory allocation
    allocated_memory_mb: int | None = None
    override_memory = data.get("overrideMemory")
    raw_memory = data.get("allocatedMemory")
    if override_memory is not False and isinstance(raw_memory, (int, float)) and raw_memory > 0:
        allocated_memory_mb = int(raw_memory)

    # Installed modpack metadata (thumbnail & version tracking)
    installed_modpack = data.get("installedModpack")
    thumbnail_url: str | None = None
    pack_id: int | None = None
    pack_file_id: int | None = None
    pack_version_name: str | None = None

    if isinstance(installed_modpack, dict):
        raw_thumb = installed_modpack.get("thumbnailUrl")
        if isinstance(raw_thumb, str) and raw_thumb.strip():
            thumbnail_url = raw_thumb.strip()

        raw_addon_id = installed_modpack.get("addonID")
        if isinstance(raw_addon_id, int):
            pack_id = raw_addon_id

        installed_file = installed_modpack.get("installedFile")
        if isinstance(installed_file, dict):
            raw_file_id = installed_file.get("id")
            if isinstance(raw_file_id, int):
                pack_file_id = raw_file_id
            raw_ver = installed_file.get("displayName") or installed_file.get("fileName")
            if isinstance(raw_ver, str) and raw_ver.strip():
                pack_version_name = raw_ver.strip()

    # Optional local profile image
    profile_image_path: Path | None = None
    raw_profile_img = data.get("profileImagePath")
    if isinstance(raw_profile_img, str) and raw_profile_img.strip():
        candidate = Path(raw_profile_img.strip())
        if not candidate.is_absolute():
            candidate = resolved_dir / candidate
        profile_image_path = candidate

    return CurseForgeInstance(
        name=name,
        instance_dir=resolved_dir,
        mc_version=mc_version,
        loader=loader,
        allocated_memory_mb=allocated_memory_mb,
        thumbnail_url=thumbnail_url,
        profile_image_path=profile_image_path,
        pack_id=pack_id,
        pack_file_id=pack_file_id,
        pack_version_name=pack_version_name,
    )


def discover_instances(instances_dir: Path) -> list[CurseForgeInstance]:
    """Discover all valid CurseForge instances in `instances_dir`."""
    if not instances_dir.is_dir():
        return []

    instances: list[CurseForgeInstance] = []
    for entry in instances_dir.iterdir():
        if not entry.is_dir():
            continue
        if not (entry / INSTANCE_JSON_NAME).is_file():
            continue
        try:
            instances.append(load_instance(entry))
        except Exception as exc:
            logger.warning("Skipping invalid instance %s: %s", entry.name, exc)

    instances.sort(key=lambda inst: inst.name.lower())
    return instances
