"""Tests for cross-OS path detection, Java lookup, and folder sanitization."""

from __future__ import annotations

from pathlib import Path

from modpack_importer.paths import (
    detect_curseforge_instances_dir,
    detect_minecraft_dir,
    find_java_executable,
    safe_folder_name,
)


def test_detect_minecraft_dir_windows(tmp_path: Path) -> None:
    appdata = tmp_path / "AppData" / "Roaming"
    result = detect_minecraft_dir(
        system="Windows",
        env={"APPDATA": str(appdata)},
        home=tmp_path,
    )
    assert result == appdata / ".minecraft"


def test_detect_minecraft_dir_windows_fallback(tmp_path: Path) -> None:
    result = detect_minecraft_dir(system="Windows", env={}, home=tmp_path)
    assert result == tmp_path / "AppData" / "Roaming" / ".minecraft"


def test_detect_minecraft_dir_macos(tmp_path: Path) -> None:
    result = detect_minecraft_dir(system="Darwin", env={}, home=tmp_path)
    assert result == tmp_path / "Library" / "Application Support" / "minecraft"


def test_detect_minecraft_dir_linux_native_preferred(tmp_path: Path) -> None:
    native = tmp_path / ".minecraft"
    flatpak = tmp_path / ".var" / "app" / "com.mojang.Minecraft" / ".minecraft"
    native.mkdir(parents=True)
    flatpak.mkdir(parents=True)
    assert detect_minecraft_dir(system="Linux", env={}, home=tmp_path) == native


def test_detect_minecraft_dir_linux_flatpak_fallback(tmp_path: Path) -> None:
    flatpak = tmp_path / ".var" / "app" / "com.mojang.Minecraft" / ".minecraft"
    flatpak.mkdir(parents=True)
    assert detect_minecraft_dir(system="Linux", env={}, home=tmp_path) == flatpak


def test_detect_minecraft_dir_override(tmp_path: Path) -> None:
    custom = tmp_path / "custom_mc"
    assert detect_minecraft_dir(custom) == custom.resolve()


def test_detect_curseforge_dir_override_normalizes(tmp_path: Path) -> None:
    cf_root = tmp_path / "curseforge"
    instances = cf_root / "minecraft" / "Instances"
    instances.mkdir(parents=True)

    assert detect_curseforge_instances_dir(cf_root) == instances.resolve()
    assert detect_curseforge_instances_dir(cf_root / "minecraft") == instances.resolve()
    assert detect_curseforge_instances_dir(instances) == instances.resolve()


def test_detect_curseforge_dir_by_os(tmp_path: Path) -> None:
    win_inst = tmp_path / "Documents" / "curseforge" / "minecraft" / "Instances"
    win_inst.mkdir(parents=True)
    assert detect_curseforge_instances_dir(system="Windows", env={}, home=tmp_path) == win_inst
    assert detect_curseforge_instances_dir(system="Darwin", env={}, home=tmp_path) == win_inst
    assert detect_curseforge_instances_dir(system="Linux", env={}, home=tmp_path) == win_inst


def test_find_java_prefers_path(monkeypatch, tmp_path: Path) -> None:
    monkeypatch.setattr("shutil.which", lambda name: "/usr/bin/java" if name == "java" else None)
    assert find_java_executable(tmp_path) == Path("/usr/bin/java")


def test_find_java_falls_back_to_bundled_runtime(monkeypatch, tmp_path: Path) -> None:
    monkeypatch.setattr("shutil.which", lambda _name: None)
    mc_dir = tmp_path / ".minecraft"
    older = mc_dir / "runtime" / "jre-legacy" / "linux" / "jre-legacy" / "bin" / "java"
    newer = mc_dir / "runtime" / "java-runtime-delta" / "linux" / "java-runtime-delta" / "bin" / "java"
    older.parent.mkdir(parents=True)
    newer.parent.mkdir(parents=True)
    older.write_text("", encoding="utf-8")
    newer.write_text("", encoding="utf-8")

    assert find_java_executable(mc_dir, system="Linux") == newer


def test_find_java_checks_curseforge_install_runtime(monkeypatch, tmp_path: Path) -> None:
    monkeypatch.setattr("shutil.which", lambda _name: None)
    cf_instances = tmp_path / "curseforge" / "minecraft" / "Instances"
    cf_instances.mkdir(parents=True)
    cf_java = (
        tmp_path
        / "curseforge"
        / "minecraft"
        / "Install"
        / "runtime"
        / "java-runtime-gamma"
        / "windows-x64"
        / "java-runtime-gamma"
        / "bin"
        / "java.exe"
    )
    cf_java.parent.mkdir(parents=True)
    cf_java.write_text("", encoding="utf-8")

    assert find_java_executable(None, cf_instances, system="Windows") == cf_java


def test_safe_folder_name() -> None:
    assert safe_folder_name('My: Pack / v1.0*?<>|"') == "My Pack v1.0"
    assert safe_folder_name("  trailing...  ") == "trailing"
    assert safe_folder_name(":::") == "modpack"
