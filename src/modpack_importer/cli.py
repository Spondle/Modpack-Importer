"""Command-line and interactive interface for modpack_importer."""

from __future__ import annotations

import argparse
import logging
import sys
from pathlib import Path
from typing import Sequence

from . import __version__
from .curseforge import discover_instances
from .launcher import DEFAULT_RAM_MB, load_state, parse_ram_arg
from .models import CurseForgeInstance, ImportMode, ImportOptions, ImportResult, SyncRecord
from .paths import detect_curseforge_instances_dir, detect_minecraft_dir
from .sync import (
    has_pending_update,
    import_instance,
    remove_imported_profile,
    sync_profiles,
)


def build_parser() -> argparse.ArgumentParser:
    """Construct the CLI argument parser."""
    parser = argparse.ArgumentParser(
        prog="cf-import",
        description="Import locally installed CurseForge Minecraft modpacks into the official Minecraft Launcher.",
    )
    parser.add_argument(
        "--version",
        action="version",
        version=f"%(prog)s {__version__}",
    )
    parser.add_argument(
        "--mc-dir",
        type=Path,
        default=None,
        help="Override the official Minecraft Launcher directory (default: auto-detected per OS).",
    )
    parser.add_argument(
        "--cf-dir",
        type=Path,
        default=None,
        help="Override the CurseForge Instances (or curseforge root) directory.",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Proceed even if the official Minecraft Launcher appears to be running.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Preview actions without installing loaders, copying files, or editing launcher_profiles.json.",
    )
    parser.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Enable verbose debug logging.",
    )

    subparsers = parser.add_subparsers(dest="command")

    # list
    subparsers.add_parser(
        "list",
        help="List locally installed CurseForge modpacks and their import status.",
    )

    # import
    imp = subparsers.add_parser(
        "import",
        help="Import one or more CurseForge modpacks into the official Minecraft Launcher.",
    )
    imp.add_argument(
        "packs",
        nargs="*",
        help="Modpack name(s) or folder name(s) to import.",
    )
    imp.add_argument(
        "--all",
        action="store_true",
        help="Import all detected CurseForge modpacks.",
    )
    imp.add_argument(
        "--copy",
        action="store_true",
        help="Copy modpack files into <mc-dir>/instances/<pack> instead of linking to CurseForge.",
    )
    imp.add_argument(
        "--dest",
        type=Path,
        default=None,
        help="Custom destination directory when using --copy (single pack only).",
    )
    imp.add_argument(
        "--ram",
        type=str,
        default=None,
        help="Memory allocation override (e.g. 6G, 4.5GB, 6144M).",
    )
    imp.add_argument(
        "--no-icon",
        action="store_true",
        help="Disable setting the modpack icon as the launcher instance icon.",
    )
    imp.add_argument(
        "--icon",
        type=Path,
        default=None,
        help="Path to a custom image file to use as the launcher instance icon.",
    )
    imp.add_argument(
        "--name",
        type=str,
        default=None,
        help="Custom launcher profile name (single pack only).",
    )

    # sync
    sync_p = subparsers.add_parser(
        "sync",
        help="Sync imported profiles with CurseForge (updates loaders, files, RAM, and icons).",
    )
    sync_p.add_argument(
        "packs",
        nargs="*",
        help="Specific imported profile name(s) to sync (default: all).",
    )

    # remove
    rm_p = subparsers.add_parser(
        "remove",
        help="Remove an imported profile from the official Minecraft Launcher.",
    )
    rm_p.add_argument(
        "pack",
        help="Profile name or profile key to remove.",
    )
    rm_p.add_argument(
        "--delete-copy",
        action="store_true",
        help="Also delete the copied instance directory (never deletes CurseForge originals).",
    )

    return parser


def _status_for_instance(
    inst: CurseForgeInstance, state: dict[str, SyncRecord]
) -> str:
    resolved = str(inst.instance_dir.resolve())
    for rec in state.values():
        if str(Path(rec.source_instance_dir).resolve()) == resolved:
            if has_pending_update(inst, rec):
                return f"{rec.mode} (update available)"
            return f"{rec.mode}ed" if rec.mode == "link" else "copied"
    return "not imported"


def _print_instances_table(
    instances: list[CurseForgeInstance], state: dict[str, SyncRecord]
) -> None:
    if not instances:
        print("No CurseForge modpacks found.")
        return

    rows: list[tuple[str, str, str, str, str, str]] = []
    for idx, inst in enumerate(instances, start=1):
        ram_str = f"{inst.allocated_memory_mb}M" if inst.allocated_memory_mb else f"{DEFAULT_RAM_MB}M*"
        status = _status_for_instance(inst, state)
        rows.append(
            (
                str(idx),
                inst.name,
                inst.mc_version or "?",
                inst.loader.display_name,
                ram_str,
                status,
            )
        )

    headers = ("#", "Name", "MC", "Loader", "RAM", "Status")
    widths = [
        max(len(headers[col]), *(len(row[col]) for row in rows))
        for col in range(len(headers))
    ]
    fmt = "  ".join(f"{{:<{w}}}" for w in widths)
    print(fmt.format(*headers))
    print("  ".join("-" * w for w in widths))
    for row in rows:
        print(fmt.format(*row))
    print("\n* default RAM (pack has no custom allocation set)")


def _print_result(result: ImportResult) -> None:
    print(f"\n[{result.profile_name}] ({result.mode.value} | {result.version_id} | {result.ram_mb} MB)")
    print(f"  gameDir: {result.game_dir}")
    for change in result.changes:
        print(f"  - {change}")
    for warn in result.warnings:
        print(f"  ! Warning: {warn}")


def _select_instances(
    instances: list[CurseForgeInstance], names: list[str], import_all: bool
) -> list[CurseForgeInstance]:
    if import_all:
        return instances
    if not names:
        raise ValueError("Specify one or more modpack names, or pass --all.")

    selected: list[CurseForgeInstance] = []
    seen: set[Path] = set()
    for query in names:
        q = query.strip().lower()
        exact = [
            inst
            for inst in instances
            if inst.name.lower() == q or inst.instance_dir.name.lower() == q
        ]
        matches = exact or [
            inst
            for inst in instances
            if q in inst.name.lower() or q in inst.instance_dir.name.lower()
        ]
        if not matches:
            raise ValueError(f"No CurseForge modpack matching {query!r}.")
        for inst in matches:
            if inst.instance_dir not in seen:
                selected.append(inst)
                seen.add(inst.instance_dir)
    return selected


def _cmd_list(mc_dir: Path, cf_dir: Path) -> int:
    print(f"Minecraft dir:  {mc_dir}")
    print(f"CurseForge dir: {cf_dir}\n")
    instances = discover_instances(cf_dir)
    state = load_state(mc_dir)
    _print_instances_table(instances, state)
    return 0


def _cmd_import(args: argparse.Namespace, mc_dir: Path, cf_dir: Path) -> int:
    instances = discover_instances(cf_dir)
    if not instances:
        print(f"No CurseForge modpacks found in {cf_dir}", file=sys.stderr)
        return 1

    targets = _select_instances(instances, args.packs, args.all)
    if len(targets) > 1 and (args.dest is not None or args.name is not None):
        print("--dest and --name can only be used when importing a single modpack.", file=sys.stderr)
        return 2

    ram_mb = parse_ram_arg(args.ram) if args.ram is not None else None
    mode = ImportMode.COPY if args.copy else ImportMode.LINK

    options = ImportOptions(
        mode=mode,
        ram_mb=ram_mb,
        enable_icon=not args.no_icon,
        custom_icon=args.icon,
        copy_dest=args.dest,
        profile_name=args.name,
        force_launcher_running=args.force,
        dry_run=args.dry_run,
        interactive=False,
    )

    for inst in targets:
        result = import_instance(inst, mc_dir, options, cf_instances_dir=cf_dir)
        _print_result(result)

    return 0


def _cmd_sync(args: argparse.Namespace, mc_dir: Path, cf_dir: Path) -> int:
    results = sync_profiles(
        mc_dir,
        names=args.packs or None,
        force=args.force,
        dry_run=args.dry_run,
        interactive=False,
        cf_instances_dir=cf_dir,
    )
    if not results:
        print("No imported modpacks found to sync.")
        return 0
    for result in results:
        _print_result(result)
    return 0


def _cmd_remove(args: argparse.Namespace, mc_dir: Path) -> int:
    record, deleted_copy = remove_imported_profile(
        mc_dir,
        args.pack,
        delete_copy=args.delete_copy,
        force=args.force,
    )
    print(f"Removed profile '{record.profile_name}' ({record.profile_key}).")
    if deleted_copy:
        print(f"Deleted copied instance folder: {record.game_dir}")
    return 0


def _prompt(text: str, default: str = "") -> str:
    suffix = f" [{default}]" if default else ""
    answer = input(f"{text}{suffix}: ").strip()
    return answer if answer else default


def _prompt_yes_no(text: str, default: bool = True) -> bool:
    hint = "Y/n" if default else "y/N"
    while True:
        answer = input(f"{text} [{hint}]: ").strip().lower()
        if not answer:
            return default
        if answer in {"y", "yes"}:
            return True
        if answer in {"n", "no"}:
            return False
        print("Please enter y or n.")


def _run_interactive(args: argparse.Namespace, mc_dir: Path, cf_dir: Path) -> int:
    print("=== CurseForge to Official Launcher Importer ===")
    print(f"Minecraft dir:  {mc_dir}")
    print(f"CurseForge dir: {cf_dir}")

    if not cf_dir.is_dir():
        print("\nCurseForge Instances directory was not found automatically.")
        entered = _prompt("Enter path to CurseForge Instances folder (or blank to quit)")
        if not entered:
            return 1
        cf_dir = detect_curseforge_instances_dir(Path(entered))

    while True:
        print("\nChoose an action:")
        print("  1. Import a modpack")
        print("  2. Sync imported modpacks")
        print("  3. List CurseForge modpacks")
        print("  4. Remove an imported profile")
        print("  5. Exit")

        choice = _prompt("Selection", "1")

        try:
            if choice == "1":
                instances = discover_instances(cf_dir)
                if not instances:
                    print(f"No CurseForge modpacks found in {cf_dir}.")
                    continue
                state = load_state(mc_dir)
                print()
                _print_instances_table(instances, state)
                pick = _prompt("\nEnter pack number (or 'all')")
                if pick.lower() == "all":
                    selected = instances
                else:
                    idx = int(pick)
                    if not 1 <= idx <= len(instances):
                        print("Invalid pack number.")
                        continue
                    selected = [instances[idx - 1]]

                mode_answer = _prompt("Mode: (l)ink or (c)opy", "l").lower()
                mode = ImportMode.COPY if mode_answer.startswith("c") else ImportMode.LINK

                default_ram = (
                    f"{selected[0].allocated_memory_mb}M"
                    if len(selected) == 1 and selected[0].allocated_memory_mb
                    else f"{DEFAULT_RAM_MB}M"
                )
                ram_input = _prompt("RAM allocation (e.g. 4G, 6144M; blank for pack default)", "")
                ram_mb = parse_ram_arg(ram_input) if ram_input else None
                if ram_mb is None and len(selected) == 1:
                    print(f"Using RAM: {default_ram}")

                enable_icon = _prompt_yes_no("Use modpack icon as launcher icon?", default=True)

                options = ImportOptions(
                    mode=mode,
                    ram_mb=ram_mb,
                    enable_icon=enable_icon,
                    force_launcher_running=args.force,
                    dry_run=args.dry_run,
                    interactive=True,
                )
                for inst in selected:
                    result = import_instance(inst, mc_dir, options, cf_instances_dir=cf_dir)
                    _print_result(result)

            elif choice == "2":
                results = sync_profiles(
                    mc_dir,
                    force=args.force,
                    dry_run=args.dry_run,
                    interactive=True,
                    cf_instances_dir=cf_dir,
                )
                if not results:
                    print("No imported modpacks found to sync.")
                else:
                    for result in results:
                        _print_result(result)

            elif choice == "3":
                print()
                _cmd_list(mc_dir, cf_dir)

            elif choice == "4":
                state = load_state(mc_dir)
                if not state:
                    print("No imported profiles found.")
                    continue
                records = sorted(state.values(), key=lambda r: r.profile_name.lower())
                print()
                for idx, rec in enumerate(records, start=1):
                    print(f"  {idx}. {rec.profile_name} ({rec.mode})")
                pick = _prompt("Enter profile number to remove")
                idx = int(pick)
                if not 1 <= idx <= len(records):
                    print("Invalid selection.")
                    continue
                target = records[idx - 1]
                delete_copy = False
                if target.mode == ImportMode.COPY.value:
                    delete_copy = _prompt_yes_no(
                        f"Also delete copied folder {target.game_dir}?", default=False
                    )
                removed, deleted = remove_imported_profile(
                    mc_dir,
                    target.profile_key,
                    delete_copy=delete_copy,
                    force=args.force,
                )
                print(f"Removed profile '{removed.profile_name}'.")
                if deleted:
                    print(f"Deleted copied folder: {removed.game_dir}")

            elif choice in {"5", "q", "quit", "exit"}:
                print("Goodbye!")
                return 0
            else:
                print("Please enter a number between 1 and 5.")
        except (ValueError, RuntimeError, FileNotFoundError) as exc:
            print(f"Error: {exc}")


def main(argv: Sequence[str] | None = None) -> int:
    """CLI entry point."""
    parser = build_parser()
    args = parser.parse_args(argv)

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.WARNING,
        format="%(levelname)s: %(message)s",
    )

    mc_dir = detect_minecraft_dir(args.mc_dir)
    cf_dir = detect_curseforge_instances_dir(args.cf_dir)

    try:
        if args.command is None:
            return _run_interactive(args, mc_dir, cf_dir)
        if args.command == "list":
            return _cmd_list(mc_dir, cf_dir)
        if args.command == "import":
            return _cmd_import(args, mc_dir, cf_dir)
        if args.command == "sync":
            return _cmd_sync(args, mc_dir, cf_dir)
        if args.command == "remove":
            return _cmd_remove(args, mc_dir)
        parser.error(f"Unknown command: {args.command}")
    except (ValueError, RuntimeError, FileNotFoundError) as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    return 0
