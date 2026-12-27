# CurseForge Modpack Importer (`cf-import`)

Import locally installed CurseForge Minecraft modpacks into the **official Minecraft Launcher** — no CurseForge API key required.

## Features

- **Cross-platform auto-detection** for Windows, macOS, and Linux (including Flatpak `.minecraft` and CurseForge paths)
- **All major mod loaders:** Forge, NeoForge (1.20.1 legacy & 1.20.2+), Fabric, Quilt, and Vanilla
- **Link or Copy mode:** link `gameDir` straight to CurseForge (zero duplicate disk space) or pass `--copy` to isolate a copy under `<mc-dir>/instances/<pack>`
- **Idempotent sync:** re-running `sync` detects modpack and mod loader updates in CurseForge, installs any new loader version, updates `lastVersionId`, and refreshes copied pack files **without overwriting your saves, options, servers, screenshots, or maps**
- **Memory allocation:** reads `allocatedMemory` from `minecraftinstance.json` (defaults to `4096M` if unset) and supports `--ram` overrides (e.g., `6G`, `4.5GB`, `6144M`)
- **Modpack icons on by default:** converts the pack's thumbnail (or local/custom image) into a `128×128` PNG Base64 Data URI embedded in `launcher_profiles.json`
- **Safe writes:** checks if the Minecraft Launcher is running before editing `launcher_profiles.json`, backs up to `launcher_profiles.json.bak`, and writes atomically
- **Interactive menu + CLI:** run bare for an interactive menu, or pass subcommands and flags directly

## Installation

Requires Python 3.10+ and `Pillow` (for icon resizing/conversion).

```bash
pip install -e .
```

Or run directly without installing:

```bash
PYTHONPATH=src python3 -m modpack_importer --help
```

## Default Paths by OS

| OS | Official `.minecraft` | CurseForge `Instances` |
| --- | --- | --- |
| **Windows** | `%APPDATA%\.minecraft` | `%USERPROFILE%\curseforge\minecraft\Instances` (or `Documents\...`) |
| **macOS** | `~/Library/Application Support/minecraft` | `~/Documents/curseforge/minecraft/Instances` |
| **Linux** | `~/.minecraft` (or Flatpak `~/.var/app/com.mojang.Minecraft/.minecraft`) | `~/curseforge/minecraft/Instances` (or `Documents\...`, Flatpak) |

Override either path anytime with `--mc-dir <path>` or `--cf-dir <path>`.

## Usage

### Interactive Mode

```bash
cf-import
```

### CLI Commands

```bash
# List locally installed CurseForge modpacks and import/update status
cf-import list

# Import a modpack (link mode, icon enabled by default, RAM from pack or 4096M)
cf-import import "All the Mods 10"

# Import as an isolated copy with custom RAM
cf-import import "All the Mods 10" --copy --ram 8G

# Import without setting a custom icon, or with your own image
cf-import import "Prominence II" --no-icon
cf-import import "Prominence II" --icon ./custom.png

# Import every installed CurseForge pack
cf-import import --all

# Preview actions without making changes
cf-import --dry-run import "All the Mods 10" --copy

# Sync all imported packs after updating them in CurseForge
cf-import sync

# Remove an imported profile (and optionally delete its copied folder)
cf-import remove "All the Mods 10" --delete-copy
```

## How CurseForge Updates Are Handled

- **Link mode (default):** Mod-only updates already live inside the shared `gameDir`. If CurseForge bumps the **mod loader version** (e.g., `neoforge-21.1.70` → `neoforge-21.1.95`), `cf-import list` will flag `(update available)` and `cf-import sync` installs the new loader and updates `lastVersionId`.
- **Copy mode (`--copy`):** `cf-import sync` cleanly refreshes pack directories (such as `mods/` and `config/`, removing stale mod JARs so duplicate-mod crashes don't happen) while preserving user data (`saves/`, `options.txt`, `optionsof.txt`, `optionsshaders.txt`, `servers.dat`, `screenshots/`, `journeymap/`, `xaero/`, `XaeroWaypoints/`, `XaeroWorldMap/`, `schematics/`, `blueprints/`, `usercache.json`, `hotbar.nbt`, `local/`, `replay_recordings/`).

## Troubleshooting

- **"The official Minecraft Launcher appears to be running":** Close the launcher before importing or syncing — it keeps `launcher_profiles.json` in memory and overwrites it when closed. Use `--force` only if it's a false positive.
- **Older Forge installers (e.g., 1.12.2 / 1.7.10):** If headless `--installClient` fails, run `cf-import` interactively so it can launch the Forge installer GUI for you, then finish the install targeting your `.minecraft` directory.
- **No Java found:** Install Java or launch vanilla Minecraft once so Mojang's bundled runtime is present under `.minecraft/runtime/`.
- **Icon download fails:** Imports still succeed; a warning is printed and you can re-run `cf-import sync` later or supply `--icon <file>`.

## Development

```bash
pytest -v
```
