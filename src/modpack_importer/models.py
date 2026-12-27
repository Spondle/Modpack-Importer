"""Data models for CurseForge modpack importing and syncing."""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
from typing import Any


class LoaderType(str, Enum):
    """Supported Minecraft mod loaders."""

    FORGE = "forge"
    NEOFORGE = "neoforge"
    FABRIC = "fabric"
    QUILT = "quilt"
    VANILLA = "vanilla"


class ImportMode(str, Enum):
    """How instance files are wired into the official Minecraft Launcher."""

    LINK = "link"
    COPY = "copy"


@dataclass(frozen=True)
class ModLoaderInfo:
    """Mod loader specification extracted from a CurseForge instance."""

    loader_type: LoaderType
    version: str
    mc_version: str
    raw_name: str = ""

    @property
    def display_name(self) -> str:
        if self.loader_type == LoaderType.VANILLA:
            return "vanilla"
        return f"{self.loader_type.value}-{self.version}" if self.version else self.loader_type.value


@dataclass(frozen=True)
class CurseForgeInstance:
    """Metadata read locally from a CurseForge instance directory."""

    name: str
    instance_dir: Path
    mc_version: str
    loader: ModLoaderInfo
    allocated_memory_mb: int | None = None
    thumbnail_url: str | None = None
    profile_image_path: Path | None = None
    pack_id: int | None = None
    pack_file_id: int | None = None
    pack_version_name: str | None = None


@dataclass
class ImportOptions:
    """Options controlling an import or sync operation."""

    mode: ImportMode = ImportMode.LINK
    ram_mb: int | None = None
    enable_icon: bool = True
    custom_icon: Path | None = None
    copy_dest: Path | None = None
    profile_name: str | None = None
    force_launcher_running: bool = False
    dry_run: bool = False
    interactive: bool = False


@dataclass
class SyncRecord:
    """Persisted metadata tracking an imported launcher profile."""

    profile_key: str
    profile_name: str
    source_instance_dir: str
    game_dir: str
    mode: str
    mc_version: str
    loader_type: str
    loader_version: str
    last_version_id: str
    pack_file_id: int | None
    ram_mb: int
    ram_overridden: bool
    icon_enabled: bool
    custom_icon_path: str | None
    synced_at: str

    def to_dict(self) -> dict[str, Any]:
        return {
            "profile_key": self.profile_key,
            "profile_name": self.profile_name,
            "source_instance_dir": self.source_instance_dir,
            "game_dir": self.game_dir,
            "mode": self.mode,
            "mc_version": self.mc_version,
            "loader_type": self.loader_type,
            "loader_version": self.loader_version,
            "last_version_id": self.last_version_id,
            "pack_file_id": self.pack_file_id,
            "ram_mb": self.ram_mb,
            "ram_overridden": self.ram_overridden,
            "icon_enabled": self.icon_enabled,
            "custom_icon_path": self.custom_icon_path,
            "synced_at": self.synced_at,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> SyncRecord:
        return cls(
            profile_key=str(data["profile_key"]),
            profile_name=str(data["profile_name"]),
            source_instance_dir=str(data["source_instance_dir"]),
            game_dir=str(data["game_dir"]),
            mode=str(data["mode"]),
            mc_version=str(data["mc_version"]),
            loader_type=str(data["loader_type"]),
            loader_version=str(data.get("loader_version", "")),
            last_version_id=str(data["last_version_id"]),
            pack_file_id=data.get("pack_file_id"),
            ram_mb=int(data["ram_mb"]),
            ram_overridden=bool(data.get("ram_overridden", False)),
            icon_enabled=bool(data.get("icon_enabled", True)),
            custom_icon_path=data.get("custom_icon_path"),
            synced_at=str(data.get("synced_at", "")),
        )


@dataclass
class ImportResult:
    """Outcome summary returned after importing or syncing a modpack."""

    profile_key: str
    profile_name: str
    game_dir: Path
    version_id: str
    mode: ImportMode
    ram_mb: int
    icon_applied: bool
    loader_installed: bool
    changes: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
