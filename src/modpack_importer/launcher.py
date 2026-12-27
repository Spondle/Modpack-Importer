"""Official Minecraft Launcher profile management and importer sync state."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import tempfile
from collections.abc import Callable
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from .models import SyncRecord

DEFAULT_RAM_MB = 4096
MIN_RAM_MB = 512
LAUNCHER_PROFILES_FILENAME = "launcher_profiles.json"
STATE_FILENAME = ".cf_importer_state.json"

_RAM_PATTERN = re.compile(r"^\s*(\d+(?:\.\d+)?)\s*([gGmM][bB]?)?\s*$")


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def is_minecraft_launcher_running(
    *,
    system: str | None = None,
    runner: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
) -> bool:
    """Return True if the official Minecraft Launcher process appears to be running."""
    os_name = system if system is not None else platform.system()

    try:
        if os_name == "Windows":
            proc = runner(
                ["tasklist", "/FO", "CSV", "/NH"],
                capture_output=True,
                text=True,
                check=False,
            )
            output = (proc.stdout or "").lower()
            return '"minecraft.exe"' in output or '"minecraftlauncher.exe"' in output

        proc = runner(
            ["ps", "-eo", "comm="],
            capture_output=True,
            text=True,
            check=False,
        )
        for line in (proc.stdout or "").splitlines():
            name = line.strip().lower()
            if name in {"minecraft-launcher", "minecraft launcher", "minecraft"}:
                return True
        return False
    except OSError:
        return False


def build_java_args(ram_mb: int) -> str:
    """Return recommended JVM arguments for modded Minecraft with the given RAM in MB."""
    return (
        f"-Xmx{ram_mb}M -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC "
        "-XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 "
        "-XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M"
    )


def parse_ram_arg(value: str) -> int:
    """Parse a human-friendly RAM string (e.g. '6G', '4.5GB', '6144M', '6144') into MB."""
    match = _RAM_PATTERN.match(value)
    if not match:
        raise ValueError(f"Invalid RAM value: {value!r}. Examples: 4G, 6GB, 6144M.")

    amount = float(match.group(1))
    unit = (match.group(2) or "m").lower()
    if unit.startswith("g"):
        mb = int(round(amount * 1024))
    else:
        mb = int(round(amount))

    if mb < MIN_RAM_MB:
        raise ValueError(f"RAM value must be at least {MIN_RAM_MB} MB (got {mb} MB).")

    return mb


def make_profile_key(instance_name: str, source_instance_dir: Path) -> str:
    """Generate a deterministic launcher profile key for a CurseForge instance."""
    slug = re.sub(r"[^a-z0-9]+", "_", instance_name.lower()).strip("_") or "pack"
    slug = slug[:32].rstrip("_") or "pack"
    digest = hashlib.sha1(str(source_instance_dir.resolve()).encode("utf-8")).hexdigest()[:8]
    return f"cf_{slug}_{digest}"


def _atomic_write_json(path: Path, data: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(data, fh, indent=2)
            fh.write("\n")
        os.replace(tmp_path, path)
    except Exception:
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)
        raise


def ensure_launcher_profiles_exists(mc_dir: Path) -> Path:
    """Ensure `<mc_dir>/launcher_profiles.json` exists with a minimal valid structure."""
    mc_dir.mkdir(parents=True, exist_ok=True)
    profiles_path = mc_dir / LAUNCHER_PROFILES_FILENAME
    if not profiles_path.exists():
        _atomic_write_json(
            profiles_path,
            {"profiles": {}, "settings": {}, "version": 3},
        )
    return profiles_path


def read_launcher_profiles(mc_dir: Path) -> dict[str, Any]:
    """Read `launcher_profiles.json`, returning a minimal dict if missing."""
    profiles_path = mc_dir / LAUNCHER_PROFILES_FILENAME
    if not profiles_path.is_file():
        return {"profiles": {}, "settings": {}, "version": 3}

    raw = profiles_path.read_text(encoding="utf-8-sig")
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise ValueError(f"Expected JSON object in {profiles_path}")
    if not isinstance(data.get("profiles"), dict):
        data["profiles"] = {}
    return data


def write_launcher_profiles(mc_dir: Path, data: dict[str, Any]) -> Path | None:
    """Atomically write `launcher_profiles.json`, backing up any existing file first."""
    profiles_path = mc_dir / LAUNCHER_PROFILES_FILENAME
    backup_path: Path | None = None
    if profiles_path.is_file():
        backup_path = mc_dir / f"{LAUNCHER_PROFILES_FILENAME}.bak"
        shutil.copy2(profiles_path, backup_path)

    _atomic_write_json(profiles_path, data)
    return backup_path


def upsert_profile(
    mc_dir: Path,
    *,
    profile_key: str,
    name: str,
    version_id: str,
    game_dir: Path,
    ram_mb: int,
    icon_data_uri: str | None,
) -> Path | None:
    """Create or update a profile entry in `launcher_profiles.json`."""
    data = read_launcher_profiles(mc_dir)
    profiles = data.setdefault("profiles", {})
    existing = profiles.get(profile_key) if isinstance(profiles.get(profile_key), dict) else {}

    now_iso = _utc_now_iso()
    profile: dict[str, Any] = dict(existing)
    profile["name"] = name
    profile["type"] = "custom"
    profile["lastVersionId"] = version_id
    profile["gameDir"] = str(game_dir)
    profile["javaArgs"] = build_java_args(ram_mb)
    profile["created"] = existing.get("created") or now_iso
    profile["lastUsed"] = existing.get("lastUsed") or now_iso

    if icon_data_uri is not None:
        profile["icon"] = icon_data_uri
    elif isinstance(profile.get("icon"), str) and profile["icon"].startswith("data:image/"):
        # Remove previously managed custom data URI when icon is explicitly disabled.
        profile.pop("icon", None)

    profiles[profile_key] = profile
    return write_launcher_profiles(mc_dir, data)


def remove_profile(mc_dir: Path, profile_key: str) -> bool:
    """Remove a profile entry from `launcher_profiles.json`. Returns True if removed."""
    profiles_path = mc_dir / LAUNCHER_PROFILES_FILENAME
    if not profiles_path.is_file():
        return False

    data = read_launcher_profiles(mc_dir)
    profiles = data.get("profiles", {})
    if profile_key not in profiles:
        return False

    del profiles[profile_key]
    write_launcher_profiles(mc_dir, data)
    return True


def load_state(mc_dir: Path) -> dict[str, SyncRecord]:
    """Load importer sync state keyed by profile_key."""
    state_path = mc_dir / STATE_FILENAME
    if not state_path.is_file():
        return {}

    data = json.loads(state_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        return {}

    records_raw = data.get("profiles", data)
    if not isinstance(records_raw, dict):
        return {}

    result: dict[str, SyncRecord] = {}
    for key, value in records_raw.items():
        if isinstance(value, dict):
            result[key] = SyncRecord.from_dict(value)
    return result


def save_state(mc_dir: Path, state: dict[str, SyncRecord]) -> None:
    """Atomically save importer sync state."""
    payload = {
        "version": 1,
        "profiles": {key: record.to_dict() for key, record in state.items()},
    }
    _atomic_write_json(mc_dir / STATE_FILENAME, payload)
