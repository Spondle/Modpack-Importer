"""Mod loader installation for Fabric, Quilt, NeoForge, and Forge."""

from __future__ import annotations

import json
import logging
import subprocess
import tempfile
import urllib.error
import urllib.request
from collections.abc import Callable
from pathlib import Path

from .launcher import (
    ensure_launcher_profiles_exists,
    read_launcher_profiles,
    write_launcher_profiles,
)
from .models import LoaderType, ModLoaderInfo

logger = logging.getLogger(__name__)

_USER_AGENT = "modpack-importer/0.1.0"
_STRAY_PROFILE_KEYS = frozenset({"forge", "neoforge", "NeoForge", "Forge"})


class LoaderInstallError(RuntimeError):
    """Raised when a mod loader cannot be downloaded or installed."""


def _download_bytes(url: str, timeout: float = 30.0) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": _USER_AGENT})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def expected_version_ids(loader: ModLoaderInfo) -> list[str]:
    """Return candidate `.minecraft/versions/<id>` names for a mod loader."""
    mc = loader.mc_version
    ver = loader.version

    if loader.loader_type == LoaderType.VANILLA:
        return [mc]
    if loader.loader_type == LoaderType.FABRIC:
        return [f"fabric-loader-{ver}-{mc}"]
    if loader.loader_type == LoaderType.QUILT:
        return [f"quilt-loader-{ver}-{mc}"]
    if loader.loader_type == LoaderType.NEOFORGE:
        return [
            f"neoforge-{ver}",
            f"forge-{mc}-{ver}",
            f"{mc}-forge-{ver}",
        ]
    if loader.loader_type == LoaderType.FORGE:
        return [
            f"{mc}-forge-{ver}",
            f"{mc}-forge{mc}-{ver}",
            f"{mc}-Forge{ver}",
            f"{mc}-Forge{ver}-{mc}",
        ]
    raise LoaderInstallError(f"Unsupported loader type: {loader.loader_type}")


def find_existing_version_id(mc_dir: Path, loader: ModLoaderInfo) -> str | None:
    """Return the installed version ID if present in `<mc_dir>/versions/`."""
    versions_dir = mc_dir / "versions"
    for candidate in expected_version_ids(loader):
        if (versions_dir / candidate / f"{candidate}.json").is_file():
            return candidate
    return None


def build_installer_urls(loader: ModLoaderInfo) -> list[str]:
    """Build ordered download URLs for a mod loader's profile JSON or installer JAR."""
    mc = loader.mc_version
    ver = loader.version

    if loader.loader_type == LoaderType.FABRIC:
        return [f"https://meta.fabricmc.net/v2/versions/loader/{mc}/{ver}/profile/json"]

    if loader.loader_type == LoaderType.QUILT:
        return [f"https://meta.quiltmc.org/v3/versions/loader/{mc}/{ver}/profile/json"]

    if loader.loader_type == LoaderType.NEOFORGE:
        legacy_url = (
            f"https://maven.neoforged.net/releases/net/neoforged/forge/"
            f"{mc}-{ver}/forge-{mc}-{ver}-installer.jar"
        )
        standard_url = (
            f"https://maven.neoforged.net/releases/net/neoforged/neoforge/"
            f"{ver}/neoforge-{ver}-installer.jar"
        )
        if mc == "1.20.1" or ver.startswith("47.1."):
            return [legacy_url, standard_url]
        return [standard_url]

    if loader.loader_type == LoaderType.FORGE:
        return [
            f"https://maven.minecraftforge.net/net/minecraftforge/forge/"
            f"{mc}-{ver}/forge-{mc}-{ver}-installer.jar",
            f"https://maven.minecraftforge.net/net/minecraftforge/forge/"
            f"{mc}-{ver}-{mc}/forge-{mc}-{ver}-{mc}-installer.jar",
        ]

    return []


def _download_with_fallback(
    urls: list[str],
    downloader: Callable[[str], bytes],
) -> tuple[bytes, str]:
    last_err: Exception | None = None
    for url in urls:
        try:
            return downloader(url), url
        except urllib.error.HTTPError as exc:
            last_err = exc
            if exc.code == 404:
                continue
            raise LoaderInstallError(f"HTTP error {exc.code} downloading {url}: {exc}") from exc
        except Exception as exc:
            last_err = exc
            continue
    raise LoaderInstallError(
        f"Failed to download loader from any URL ({', '.join(urls)}): {last_err}"
    )


def _snapshot_version_dirs(mc_dir: Path) -> set[str]:
    versions_dir = mc_dir / "versions"
    if not versions_dir.is_dir():
        return set()
    result: set[str] = set()
    for entry in versions_dir.iterdir():
        if entry.is_dir() and (entry / f"{entry.name}.json").is_file():
            result.add(entry.name)
    return result


def _cleanup_stray_profiles(mc_dir: Path, pre_existing_keys: set[str]) -> None:
    """Remove generic Forge/NeoForge launcher profiles created by the installer JAR."""
    data = read_launcher_profiles(mc_dir)
    profiles = data.get("profiles", {})
    removed = False
    for key in list(profiles.keys()):
        if key in pre_existing_keys:
            continue
        if key in _STRAY_PROFILE_KEYS or key.lower().startswith(("forge", "neoforge")):
            del profiles[key]
            removed = True
    if removed:
        write_launcher_profiles(mc_dir, data)


def _install_meta_json_loader(
    mc_dir: Path,
    loader: ModLoaderInfo,
    downloader: Callable[[str], bytes],
) -> str:
    urls = build_installer_urls(loader)
    raw_bytes, url = _download_with_fallback(urls, downloader)
    try:
        profile_json = json.loads(raw_bytes.decode("utf-8"))
    except Exception as exc:
        raise LoaderInstallError(f"Invalid profile JSON from {url}: {exc}") from exc

    version_id = profile_json.get("id")
    if not isinstance(version_id, str) or not version_id.strip():
        raise LoaderInstallError(f"Profile JSON from {url} is missing a valid 'id' field.")

    version_id = version_id.strip()
    version_dir = mc_dir / "versions" / version_id
    version_dir.mkdir(parents=True, exist_ok=True)
    (version_dir / f"{version_id}.json").write_text(
        json.dumps(profile_json, indent=2) + "\n",
        encoding="utf-8",
    )
    return version_id


def _detect_new_version_id(
    mc_dir: Path,
    loader: ModLoaderInfo,
    before_versions: set[str],
) -> str | None:
    existing = find_existing_version_id(mc_dir, loader)
    if existing is not None:
        return existing
    after_versions = _snapshot_version_dirs(mc_dir)
    created = sorted(after_versions - before_versions)
    if created:
        return created[0]
    return None


def _install_jar_loader(
    mc_dir: Path,
    loader: ModLoaderInfo,
    *,
    java_path: Path | None,
    interactive: bool,
    downloader: Callable[[str], bytes],
    runner: Callable[..., subprocess.CompletedProcess[str]],
) -> str:
    if java_path is None:
        raise LoaderInstallError(
            f"Java is required to install {loader.display_name}, but no Java executable was found. "
            "Install Java (or launch Minecraft once so Mojang's bundled runtime exists) and retry."
        )

    ensure_launcher_profiles_exists(mc_dir)
    pre_existing_profiles = set(read_launcher_profiles(mc_dir).get("profiles", {}).keys())
    before_versions = _snapshot_version_dirs(mc_dir)

    urls = build_installer_urls(loader)
    jar_bytes, _ = _download_with_fallback(urls, downloader)

    with tempfile.TemporaryDirectory(prefix="cf_loader_") as tmpdir:
        jar_path = Path(tmpdir) / f"{loader.loader_type.value}-installer.jar"
        jar_path.write_bytes(jar_bytes)

        if loader.loader_type == LoaderType.NEOFORGE:
            attempts = ["--install-client", "--installClient"]
        else:
            attempts = ["--installClient"]

        last_stderr = ""
        detected: str | None = None

        for flag in attempts:
            cmd = [str(java_path), "-jar", str(jar_path), flag, str(mc_dir)]
            logger.debug("Running loader installer: %s", cmd)
            proc = runner(cmd, capture_output=True, text=True, check=False)
            detected = _detect_new_version_id(mc_dir, loader, before_versions)
            if proc.returncode == 0 and detected is not None:
                break
            last_stderr = (proc.stderr or proc.stdout or "").strip()
            detected = None

        if detected is None and interactive:
            print(
                f"Headless install for {loader.display_name} did not complete. "
                f"Launching the installer GUI — please install the client into: {mc_dir}"
            )
            runner([str(java_path), "-jar", str(jar_path)], check=False)
            detected = _detect_new_version_id(mc_dir, loader, before_versions)

        if detected is None:
            detail = f"\nInstaller output:\n{last_stderr[:500]}" if last_stderr else ""
            raise LoaderInstallError(
                f"Failed to install {loader.display_name} headlessly.{detail}\n"
                "For older Forge versions, re-run in interactive mode (or run the "
                "official installer GUI manually) and then retry the import."
            )

    _cleanup_stray_profiles(mc_dir, pre_existing_profiles)
    return detected


def install_loader(
    mc_dir: Path,
    loader: ModLoaderInfo,
    *,
    java_path: Path | None = None,
    interactive: bool = False,
    dry_run: bool = False,
    downloader: Callable[[str], bytes] = _download_bytes,
    runner: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
) -> tuple[str, bool]:
    """Ensure `loader` is installed in `mc_dir`.

    Returns `(version_id, installed_now)`.
    """
    existing = find_existing_version_id(mc_dir, loader)
    if existing is not None:
        return existing, False

    if loader.loader_type == LoaderType.VANILLA:
        return loader.mc_version, False

    if dry_run:
        return expected_version_ids(loader)[0], True

    if loader.loader_type in {LoaderType.FABRIC, LoaderType.QUILT}:
        version_id = _install_meta_json_loader(mc_dir, loader, downloader)
        return version_id, True

    version_id = _install_jar_loader(
        mc_dir,
        loader,
        java_path=java_path,
        interactive=interactive,
        downloader=downloader,
        runner=runner,
    )
    return version_id, True
