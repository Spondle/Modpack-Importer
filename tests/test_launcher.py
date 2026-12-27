"""Tests for launcher_profiles.json, backup, RAM parsing, and process checks."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest

from modpack_importer.launcher import (
    build_java_args,
    is_minecraft_launcher_running,
    make_profile_key,
    parse_ram_arg,
    read_launcher_profiles,
    upsert_profile,
)


def test_parse_ram_arg_valid() -> None:
    assert parse_ram_arg("6G") == 6144
    assert parse_ram_arg("6gb") == 6144
    assert parse_ram_arg("4.5G") == 4608
    assert parse_ram_arg("6144M") == 6144
    assert parse_ram_arg("6144MB") == 6144
    assert parse_ram_arg("4096") == 4096


@pytest.mark.parametrize("bad", ["", "abc", "256M", "0.2G", "-4G"])
def test_parse_ram_arg_invalid(bad: str) -> None:
    with pytest.raises(ValueError):
        parse_ram_arg(bad)


def test_make_profile_key_deterministic(tmp_path: Path) -> None:
    k1 = make_profile_key("All the Mods 10!", tmp_path / "ATM10")
    k2 = make_profile_key("All the Mods 10!", tmp_path / "ATM10")
    k3 = make_profile_key("All the Mods 10!", tmp_path / "ATM10-copy")
    assert k1 == k2
    assert k1 != k3
    assert k1.startswith("cf_all_the_mods_10_")


def test_upsert_profile_creates_backup_and_preserves_other_profiles(tmp_path: Path) -> None:
    original = {
        "profiles": {
            "vanilla_keep": {
                "name": "Latest Release",
                "type": "latest-release",
                "lastVersionId": "latest-release",
            }
        },
        "settings": {"crashAssistance": True},
        "version": 3,
    }
    profiles_file = tmp_path / "launcher_profiles.json"
    profiles_file.write_text(json.dumps(original), encoding="utf-8")

    upsert_profile(
        tmp_path,
        profile_key="cf_test_12345678",
        name="Test Pack",
        version_id="fabric-loader-0.16.5-1.21.1",
        game_dir=tmp_path / "instances" / "Test Pack",
        ram_mb=6144,
        icon_data_uri="data:image/png;base64,AAAA",
    )

    backup = tmp_path / "launcher_profiles.json.bak"
    assert backup.is_file()
    assert json.loads(backup.read_text(encoding="utf-8")) == original

    updated = read_launcher_profiles(tmp_path)
    assert updated["settings"] == {"crashAssistance": True}
    assert "vanilla_keep" in updated["profiles"]
    prof = updated["profiles"]["cf_test_12345678"]
    assert prof["name"] == "Test Pack"
    assert prof["lastVersionId"] == "fabric-loader-0.16.5-1.21.1"
    assert prof["javaArgs"] == build_java_args(6144)
    assert prof["icon"] == "data:image/png;base64,AAAA"

    created = prof["created"]
    # Updating with icon disabled removes custom data URI while preserving `created`
    upsert_profile(
        tmp_path,
        profile_key="cf_test_12345678",
        name="Test Pack",
        version_id="fabric-loader-0.16.6-1.21.1",
        game_dir=tmp_path / "instances" / "Test Pack",
        ram_mb=8192,
        icon_data_uri=None,
    )
    prof2 = read_launcher_profiles(tmp_path)["profiles"]["cf_test_12345678"]
    assert prof2["created"] == created
    assert "icon" not in prof2


def test_is_minecraft_launcher_running() -> None:
    def win_running(cmd, **_kwargs):
        return subprocess.CompletedProcess(
            cmd, 0, stdout='"MinecraftLauncher.exe","1234","Console","1","50,000 K"\n', stderr=""
        )

    def win_idle(cmd, **_kwargs):
        return subprocess.CompletedProcess(
            cmd, 0, stdout='"explorer.exe","100","Console","1","20,000 K"\n', stderr=""
        )

    def linux_running(cmd, **_kwargs):
        return subprocess.CompletedProcess(cmd, 0, stdout="bash\nminecraft-launcher\n", stderr="")

    def linux_idle(cmd, **_kwargs):
        return subprocess.CompletedProcess(cmd, 0, stdout="bash\npython3\n", stderr="")

    assert is_minecraft_launcher_running(system="Windows", runner=win_running) is True
    assert is_minecraft_launcher_running(system="Windows", runner=win_idle) is False
    assert is_minecraft_launcher_running(system="Linux", runner=linux_running) is True
    assert is_minecraft_launcher_running(system="Linux", runner=linux_idle) is False
