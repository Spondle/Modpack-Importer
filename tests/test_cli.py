"""Tests for CLI subcommands and interactive menu."""

from __future__ import annotations

import json
from pathlib import Path

from modpack_importer import cli
from modpack_importer.launcher import load_state, read_launcher_profiles


def _setup_env(tmp_path: Path) -> tuple[Path, Path]:
    mc_dir = tmp_path / ".minecraft"
    mc_dir.mkdir()
    cf_dir = tmp_path / "Instances"
    pack_dir = cf_dir / "BetterMC"
    pack_dir.mkdir(parents=True)
    (pack_dir / "mods").mkdir()
    (pack_dir / "mods" / "cool.jar").write_text("jar", encoding="utf-8")
    (pack_dir / "minecraftinstance.json").write_text(
        json.dumps(
            {
                "name": "Better MC",
                "gameVersion": "1.21.1",
                "baseModLoader": {
                    "name": "fabric-0.16.5-1.21.1",
                    "type": 4,
                    "forgeVersion": "0.16.5",
                    "minecraftVersion": "1.21.1",
                },
                "overrideMemory": True,
                "allocatedMemory": 4096,
                "installedModpack": {
                    "addonID": 777,
                    "installedFile": {"id": 100},
                },
            }
        ),
        encoding="utf-8",
    )
    # Pre-install Fabric version JSON so no network is required.
    vid = "fabric-loader-0.16.5-1.21.1"
    vdir = mc_dir / "versions" / vid
    vdir.mkdir(parents=True)
    (vdir / f"{vid}.json").write_text(json.dumps({"id": vid}), encoding="utf-8")
    return mc_dir, cf_dir


def test_cli_list_import_sync_remove(tmp_path: Path, monkeypatch, capsys) -> None:
    mc_dir, cf_dir = _setup_env(tmp_path)
    monkeypatch.setattr("modpack_importer.sync.is_minecraft_launcher_running", lambda: False)

    # List initially shows "not imported"
    assert cli.main(["--mc-dir", str(mc_dir), "--cf-dir", str(cf_dir), "list"]) == 0
    out = capsys.readouterr().out
    assert "Better MC" in out
    assert "not imported" in out

    # Import with --copy --ram 6G --no-icon
    rc = cli.main(
        [
            "--mc-dir",
            str(mc_dir),
            "--cf-dir",
            str(cf_dir),
            "import",
            "Better MC",
            "--copy",
            "--ram",
            "6G",
            "--no-icon",
        ]
    )
    assert rc == 0
    profiles = read_launcher_profiles(mc_dir)["profiles"]
    assert len(profiles) == 1
    prof = next(iter(profiles.values()))
    assert "-Xmx6144M" in prof["javaArgs"]
    assert "icon" not in prof

    # Bump pack file id in CurseForge and verify `list` flags update available
    manifest_path = cf_dir / "BetterMC" / "minecraftinstance.json"
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    data["installedModpack"]["installedFile"]["id"] = 101
    manifest_path.write_text(json.dumps(data), encoding="utf-8")

    assert cli.main(["--mc-dir", str(mc_dir), "--cf-dir", str(cf_dir), "list"]) == 0
    out = capsys.readouterr().out
    assert "update available" in out

    # Sync
    assert cli.main(["--mc-dir", str(mc_dir), "--cf-dir", str(cf_dir), "sync"]) == 0
    out = capsys.readouterr().out
    assert "100 -> 101" in out

    # Remove with --delete-copy
    assert (
        cli.main(
            ["--mc-dir", str(mc_dir), "--cf-dir", str(cf_dir), "remove", "Better MC", "--delete-copy"]
        )
        == 0
    )
    assert load_state(mc_dir) == {}
    assert not (mc_dir / "instances" / "Better MC").exists()
    assert (cf_dir / "BetterMC").is_dir()


def test_cli_interactive_import_and_exit(tmp_path: Path, monkeypatch, capsys) -> None:
    mc_dir, cf_dir = _setup_env(tmp_path)
    monkeypatch.setattr("modpack_importer.sync.is_minecraft_launcher_running", lambda: False)

    # Sequence: 1 (Import), 1 (Better MC), l (link), "" (default RAM), n (no icon), 5 (Exit)
    answers = iter(["1", "1", "l", "", "n", "5"])
    monkeypatch.setattr("builtins.input", lambda _prompt="": next(answers))

    rc = cli.main(["--mc-dir", str(mc_dir), "--cf-dir", str(cf_dir)])
    assert rc == 0
    out = capsys.readouterr().out
    assert "Better MC" in out
    assert "Goodbye!" in out
    assert len(load_state(mc_dir)) == 1
