"""Cross-platform path and Java runtime detection utilities."""

from __future__ import annotations

import os
import platform
import re
import shutil
from collections.abc import Mapping
from pathlib import Path

_PREFERRED_RUNTIMES = (
    "java-runtime-delta",
    "java-runtime-gamma",
    "java-runtime-beta",
    "java-runtime-alpha",
    "jre-legacy",
)

_WINDOWS_RESERVED_CHARS = re.compile(r'[<>:"/\\|?*\x00-\x1f]')


def detect_minecraft_dir(
    override: Path | None = None,
    *,
    system: str | None = None,
    env: Mapping[str, str] | None = None,
    home: Path | None = None,
) -> Path:
    """Return the official Minecraft Launcher data directory for the current OS."""
    if override is not None:
        return override.expanduser().resolve()

    os_name = system if system is not None else platform.system()
    environ = env if env is not None else os.environ
    home_dir = home if home is not None else Path.home()

    if os_name == "Windows":
        appdata = environ.get("APPDATA")
        if appdata:
            return Path(appdata) / ".minecraft"
        return home_dir / "AppData" / "Roaming" / ".minecraft"

    if os_name == "Darwin":
        return home_dir / "Library" / "Application Support" / "minecraft"

    # Linux and other POSIX systems: check native first, then Flatpak.
    native = home_dir / ".minecraft"
    if native.exists():
        return native

    flatpak = home_dir / ".var" / "app" / "com.mojang.Minecraft" / ".minecraft"
    if flatpak.exists():
        return flatpak

    return native


def detect_curseforge_instances_dir(
    override: Path | None = None,
    *,
    system: str | None = None,
    env: Mapping[str, str] | None = None,
    home: Path | None = None,
) -> Path:
    """Return the CurseForge Minecraft Instances directory for the current OS."""
    if override is not None:
        path = override.expanduser().resolve()
        nested_mc_instances = path / "minecraft" / "Instances"
        if nested_mc_instances.is_dir():
            return nested_mc_instances
        nested_instances = path / "Instances"
        if nested_instances.is_dir():
            return nested_instances
        return path

    os_name = system if system is not None else platform.system()
    environ = env if env is not None else os.environ
    home_dir = home if home is not None else Path.home()

    if os_name == "Windows":
        userprofile = Path(environ.get("USERPROFILE", str(home_dir)))
        candidates = [
            home_dir / "curseforge" / "minecraft" / "Instances",
            userprofile / "curseforge" / "minecraft" / "Instances",
            home_dir / "Documents" / "curseforge" / "minecraft" / "Instances",
        ]
    elif os_name == "Darwin":
        candidates = [
            home_dir / "Documents" / "curseforge" / "minecraft" / "Instances",
            home_dir / "curseforge" / "minecraft" / "Instances",
        ]
    else:
        candidates = [
            home_dir / "curseforge" / "minecraft" / "Instances",
            home_dir / "Documents" / "curseforge" / "minecraft" / "Instances",
            home_dir
            / ".var"
            / "app"
            / "com.curseforge.CurseForge"
            / "data"
            / "curseforge"
            / "minecraft"
            / "Instances",
        ]

    for candidate in candidates:
        if candidate.is_dir():
            return candidate

    return candidates[0]


def _java_bin_name(system: str) -> str:
    return "java.exe" if system == "Windows" else "java"


def _search_runtime_root(runtime_root: Path, java_bin: str) -> Path | None:
    if not runtime_root.is_dir():
        return None

    # Build ordered list of runtime directories to inspect.
    preferred: list[Path] = []
    seen: set[Path] = set()
    for name in _PREFERRED_RUNTIMES:
        candidate = runtime_root / name
        if candidate.is_dir():
            preferred.append(candidate)
            seen.add(candidate)

    for entry in sorted(runtime_root.iterdir()):
        if entry.is_dir() and entry not in seen:
            preferred.append(entry)

    for rt_dir in preferred:
        # Layout is typically runtime/<name>/<os-arch>/<name>/bin/java
        matches = sorted(rt_dir.rglob(f"bin/{java_bin}"))
        for match in matches:
            if match.is_file():
                return match

    return None


def find_java_executable(
    mc_dir: Path | None = None,
    cf_instances_dir: Path | None = None,
    *,
    system: str | None = None,
) -> Path | None:
    """Locate a Java executable via PATH, Minecraft runtime, or CurseForge runtime."""
    os_name = system if system is not None else platform.system()

    on_path = shutil.which("java")
    if on_path:
        return Path(on_path)

    java_bin = _java_bin_name(os_name)
    search_roots: list[Path] = []

    if mc_dir is not None:
        search_roots.append(mc_dir / "runtime")

    if os_name == "Windows":
        search_roots.append(
            Path("C:/Program Files (x86)/Minecraft Launcher/runtime")
        )

    if cf_instances_dir is not None:
        search_roots.append(cf_instances_dir.parent / "Install" / "runtime")

    for root in search_roots:
        found = _search_runtime_root(root, java_bin)
        if found is not None:
            return found

    return None


def safe_folder_name(name: str) -> str:
    """Sanitize a modpack name into a safe cross-platform directory name."""
    cleaned = _WINDOWS_RESERVED_CHARS.sub("", name)
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    cleaned = cleaned.rstrip(". ")
    return cleaned or "modpack"
