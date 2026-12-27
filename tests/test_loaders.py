"""Tests for Fabric, Quilt, NeoForge, Forge, and Vanilla loader installation."""

from __future__ import annotations

import json
import subprocess
import urllib.error
from pathlib import Path

import pytest

from modpack_importer.launcher import read_launcher_profiles, write_launcher_profiles
from modpack_importer.loaders import (
    LoaderInstallError,
    build_installer_urls,
    expected_version_ids,
    install_loader,
)
from modpack_importer.models import LoaderType, ModLoaderInfo


def test_install_skips_when_already_installed(tmp_path: Path) -> None:
    loader = ModLoaderInfo(LoaderType.FABRIC, "0.16.5", "1.21.1")
    vid = expected_version_ids(loader)[0]
    vdir = tmp_path / "versions" / vid
    vdir.mkdir(parents=True)
    (vdir / f"{vid}.json").write_text(json.dumps({"id": vid}), encoding="utf-8")

    result_vid, installed = install_loader(
        tmp_path,
        loader,
        downloader=lambda _u: (_ for _ in ()).throw(AssertionError("should not download")),
    )
    assert result_vid == vid
    assert installed is False


def test_install_fabric_and_quilt_meta_json(tmp_path: Path) -> None:
    for ltype, ver, mc, prefix in [
        (LoaderType.FABRIC, "0.16.5", "1.21.1", "fabric-loader-"),
        (LoaderType.QUILT, "0.26.4", "1.21", "quilt-loader-"),
    ]:
        loader = ModLoaderInfo(ltype, ver, mc)
        expected_id = f"{prefix}{ver}-{mc}"
        requested: list[str] = []

        def fake_dl(url: str, eid: str = expected_id) -> bytes:
            requested.append(url)
            return json.dumps({"id": eid, "inheritsFrom": mc}).encode("utf-8")

        vid, installed = install_loader(tmp_path, loader, downloader=fake_dl)
        assert vid == expected_id
        assert installed is True
        assert (tmp_path / "versions" / vid / f"{vid}.json").is_file()
        assert len(requested) == 1


def test_neoforge_urls_standard_and_legacy() -> None:
    standard = build_installer_urls(ModLoaderInfo(LoaderType.NEOFORGE, "21.1.72", "1.21.1"))
    assert standard == [
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.72/neoforge-21.1.72-installer.jar"
    ]

    legacy = build_installer_urls(ModLoaderInfo(LoaderType.NEOFORGE, "47.1.106", "1.20.1"))
    assert "net/neoforged/forge/1.20.1-47.1.106" in legacy[0]
    assert "net/neoforged/neoforge/47.1.106" in legacy[1]


def test_neoforge_install_creates_profiles_and_cleans_stray_profile(tmp_path: Path) -> None:
    mc_dir = tmp_path / ".minecraft"
    loader = ModLoaderInfo(LoaderType.NEOFORGE, "21.1.72", "1.21.1")
    calls: list[list[str]] = []

    def fake_runner(cmd: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
        calls.append(cmd)
        # Installer expects launcher_profiles.json to already exist!
        assert (mc_dir / "launcher_profiles.json").is_file()
        vdir = mc_dir / "versions" / "neoforge-21.1.72"
        vdir.mkdir(parents=True, exist_ok=True)
        (vdir / "neoforge-21.1.72.json").write_text('{"id": "neoforge-21.1.72"}', encoding="utf-8")
        # Simulate installer adding a stray generic "NeoForge" profile
        data = read_launcher_profiles(mc_dir)
        data["profiles"]["NeoForge"] = {"name": "NeoForge"}
        write_launcher_profiles(mc_dir, data)
        return subprocess.CompletedProcess(cmd, 0, stdout="ok", stderr="")

    vid, installed = install_loader(
        mc_dir,
        loader,
        java_path=Path("/usr/bin/java"),
        downloader=lambda _u: b"FAKEJAR",
        runner=fake_runner,
    )
    assert vid == "neoforge-21.1.72"
    assert installed is True
    assert "--install-client" in calls[0]
    # Stray profile removed!
    assert "NeoForge" not in read_launcher_profiles(mc_dir)["profiles"]


def test_forge_preserves_preexisting_forge_profile(tmp_path: Path) -> None:
    mc_dir = tmp_path / ".minecraft"
    write_launcher_profiles(
        mc_dir,
        {"profiles": {"forge": {"name": "My Existing Forge"}}, "settings": {}, "version": 3},
    )
    loader = ModLoaderInfo(LoaderType.FORGE, "47.3.0", "1.20.1")

    def fake_runner(cmd: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
        vdir = mc_dir / "versions" / "1.20.1-forge-47.3.0"
        vdir.mkdir(parents=True, exist_ok=True)
        (vdir / "1.20.1-forge-47.3.0.json").write_text(
            '{"id": "1.20.1-forge-47.3.0"}', encoding="utf-8"
        )
        return subprocess.CompletedProcess(cmd, 0, stdout="ok", stderr="")

    vid, installed = install_loader(
        mc_dir,
        loader,
        java_path=Path("/usr/bin/java"),
        downloader=lambda _u: b"FAKEJAR",
        runner=fake_runner,
    )
    assert vid == "1.20.1-forge-47.3.0"
    assert installed is True
    assert "forge" in read_launcher_profiles(mc_dir)["profiles"]


def test_forge_headless_failure_non_interactive_raises(tmp_path: Path) -> None:
    mc_dir = tmp_path / ".minecraft"
    loader = ModLoaderInfo(LoaderType.FORGE, "14.23.5.2860", "1.12.2")

    def fail_runner(cmd: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
        return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="No GUI available")

    with pytest.raises(LoaderInstallError, match="Failed to install forge-14.23.5.2860 headlessly"):
        install_loader(
            mc_dir,
            loader,
            java_path=Path("/usr/bin/java"),
            interactive=False,
            downloader=lambda _u: b"FAKEJAR",
            runner=fail_runner,
        )


def test_forge_headless_failure_interactive_gui_fallback(tmp_path: Path) -> None:
    mc_dir = tmp_path / ".minecraft"
    loader = ModLoaderInfo(LoaderType.FORGE, "14.23.5.2860", "1.12.2")
    calls: list[list[str]] = []

    def fallback_runner(cmd: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
        calls.append(cmd)
        if "--installClient" in cmd:
            return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="headless unsupported")
        # GUI invocation succeeds and writes version json
        vdir = mc_dir / "versions" / "1.12.2-forge-14.23.5.2860"
        vdir.mkdir(parents=True, exist_ok=True)
        (vdir / "1.12.2-forge-14.23.5.2860.json").write_text(
            '{"id": "1.12.2-forge-14.23.5.2860"}', encoding="utf-8"
        )
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    vid, installed = install_loader(
        mc_dir,
        loader,
        java_path=Path("/usr/bin/java"),
        interactive=True,
        downloader=lambda _u: b"FAKEJAR",
        runner=fallback_runner,
    )
    assert vid == "1.12.2-forge-14.23.5.2860"
    assert installed is True
    assert len(calls) == 2
    assert "--installClient" not in calls[1]


def test_forge_url_404_tries_fallback(tmp_path: Path) -> None:
    mc_dir = tmp_path / ".minecraft"
    loader = ModLoaderInfo(LoaderType.FORGE, "14.23.5.2860", "1.12.2")
    tried: list[str] = []

    def dl_with_404(url: str) -> bytes:
        tried.append(url)
        if len(tried) == 1:
            raise urllib.error.HTTPError(url, 404, "Not Found", {}, None)  # type: ignore[arg-type]
        return b"FAKEJAR"

    def ok_runner(cmd: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
        vdir = mc_dir / "versions" / "1.12.2-forge-14.23.5.2860"
        vdir.mkdir(parents=True, exist_ok=True)
        (vdir / "1.12.2-forge-14.23.5.2860.json").write_text("{}", encoding="utf-8")
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    vid, installed = install_loader(
        mc_dir,
        loader,
        java_path=Path("/usr/bin/java"),
        downloader=dl_with_404,
        runner=ok_runner,
    )
    assert len(tried) == 2
    assert vid == "1.12.2-forge-14.23.5.2860"
    assert installed is True


def test_dry_run_and_vanilla(tmp_path: Path) -> None:
    vid, installed = install_loader(
        tmp_path, ModLoaderInfo(LoaderType.FABRIC, "0.16.5", "1.21.1"), dry_run=True
    )
    assert vid == "fabric-loader-0.16.5-1.21.1"
    assert installed is True
    assert not (tmp_path / "versions").exists()

    vid_v, installed_v = install_loader(
        tmp_path, ModLoaderInfo(LoaderType.VANILLA, "", "1.21.4")
    )
    assert vid_v == "1.21.4"
    assert installed_v is False
