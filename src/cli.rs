//! Command-line and interactive interface for cf-import.

use crate::curseforge::discover_instances;
use crate::launcher::{load_state, parse_ram_arg, DEFAULT_RAM_MB};
use crate::models::{CurseForgeInstance, ImportMode, ImportOptions, ImportResult, SyncRecord};
use crate::paths::{detect_curseforge_instances_dir, detect_minecraft_dir, resolve_path};
use crate::sync::{
    has_pending_update, import_instance, remove_imported_profile, sync_profiles,
};
use clap::{Parser, Subcommand};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Parser)]
#[command(
    name = "cf-import",
    version,
    about = "Import locally installed CurseForge Minecraft modpacks into the official Minecraft Launcher."
)]
pub struct Cli {
    /// Override the official Minecraft Launcher directory (default: auto-detected per OS).
    #[arg(long, global = true)]
    pub mc_dir: Option<PathBuf>,

    /// Override the CurseForge Instances (or curseforge root) directory.
    #[arg(long, global = true)]
    pub cf_dir: Option<PathBuf>,

    /// Proceed even if the official Minecraft Launcher appears to be running.
    #[arg(long, global = true)]
    pub force: bool,

    /// Preview actions without installing loaders, copying files, or editing launcher_profiles.json.
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Enable verbose output.
    #[arg(short, long, global = true)]
    pub verbose: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// List locally installed CurseForge modpacks and their import status.
    List,

    /// Import one or more CurseForge modpacks into the official Minecraft Launcher.
    Import {
        /// Modpack name(s) or folder name(s) to import.
        packs: Vec<String>,

        /// Import all detected CurseForge modpacks.
        #[arg(long)]
        all: bool,

        /// Copy modpack files into <mc-dir>/instances/<pack> instead of linking to CurseForge.
        #[arg(long)]
        copy: bool,

        /// Custom destination directory when using --copy (single pack only).
        #[arg(long)]
        dest: Option<PathBuf>,

        /// Memory allocation override (e.g. 6G, 4.5GB, 6144M).
        #[arg(long)]
        ram: Option<String>,

        /// Disable setting the modpack icon as the launcher instance icon.
        #[arg(long)]
        no_icon: bool,

        /// Path to a custom image file to use as the launcher instance icon.
        #[arg(long)]
        icon: Option<PathBuf>,

        /// Custom launcher profile name (single pack only).
        #[arg(long)]
        name: Option<String>,
    },

    /// Sync imported profiles with CurseForge (updates loaders, files, RAM, and icons).
    Sync {
        /// Specific imported profile name(s) to sync (default: all).
        packs: Vec<String>,
    },

    /// Remove an imported profile from the official Minecraft Launcher.
    Remove {
        /// Profile name or profile key to remove.
        pack: String,

        /// Also delete the copied instance directory (never deletes CurseForge originals).
        #[arg(long)]
        delete_copy: bool,
    },
}

fn status_for_instance(inst: &CurseForgeInstance, state: &HashMap<String, SyncRecord>) -> String {
    let resolved = resolve_path(&inst.instance_dir);
    for rec in state.values() {
        if resolve_path(Path::new(&rec.source_instance_dir)) == resolved {
            if has_pending_update(inst, rec) {
                return format!("{} (update available)", rec.mode);
            }
            return if rec.mode == "link" {
                "linked".to_string()
            } else {
                "copied".to_string()
            };
        }
    }
    "not imported".to_string()
}

fn write_instances_table(
    out: &mut dyn Write,
    instances: &[CurseForgeInstance],
    state: &HashMap<String, SyncRecord>,
) -> io::Result<()> {
    if instances.is_empty() {
        writeln!(out, "No CurseForge modpacks found.")?;
        return Ok(());
    }

    let rows: Vec<[String; 6]> = instances
        .iter()
        .enumerate()
        .map(|(i, inst)| {
            let ram = match inst.allocated_memory_mb {
                Some(m) => format!("{m}M"),
                None => format!("{DEFAULT_RAM_MB}M*"),
            };
            let mc = if inst.mc_version.is_empty() {
                "?".to_string()
            } else {
                inst.mc_version.clone()
            };
            [
                (i + 1).to_string(),
                inst.name.clone(),
                mc,
                inst.loader.display_name(),
                ram,
                status_for_instance(inst, state),
            ]
        })
        .collect();

    let headers = ["#", "Name", "MC", "Loader", "RAM", "Status"];
    let mut widths = [0usize; 6];
    for col in 0..6 {
        widths[col] = headers[col].len();
        for row in &rows {
            widths[col] = widths[col].max(row[col].len());
        }
    }

    writeln!(
        out,
        "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {:<w4$}  {:<w5$}",
        headers[0],
        headers[1],
        headers[2],
        headers[3],
        headers[4],
        headers[5],
        w0 = widths[0],
        w1 = widths[1],
        w2 = widths[2],
        w3 = widths[3],
        w4 = widths[4],
        w5 = widths[5],
    )?;
    writeln!(
        out,
        "{}  {}  {}  {}  {}  {}",
        "-".repeat(widths[0]),
        "-".repeat(widths[1]),
        "-".repeat(widths[2]),
        "-".repeat(widths[3]),
        "-".repeat(widths[4]),
        "-".repeat(widths[5]),
    )?;
    for row in &rows {
        writeln!(
            out,
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {:<w4$}  {:<w5$}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            row[5],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
            w4 = widths[4],
            w5 = widths[5],
        )?;
    }
    writeln!(out, "\n* default RAM (pack has no custom allocation set)")?;
    Ok(())
}

fn write_result(out: &mut dyn Write, result: &ImportResult) -> io::Result<()> {
    writeln!(
        out,
        "\n[{}] ({} | {} | {} MB)",
        result.profile_name,
        result.mode.as_str(),
        result.version_id,
        result.ram_mb
    )?;
    writeln!(out, "  gameDir: {}", result.game_dir.display())?;
    for change in &result.changes {
        writeln!(out, "  - {change}")?;
    }
    for warn in &result.warnings {
        writeln!(out, "  ! Warning: {warn}")?;
    }
    Ok(())
}

fn select_instances(
    instances: &[CurseForgeInstance],
    names: &[String],
    import_all: bool,
) -> Result<Vec<CurseForgeInstance>, String> {
    if import_all {
        return Ok(instances.to_vec());
    }
    if names.is_empty() {
        return Err("Specify one or more modpack names, or pass --all.".to_string());
    }

    let mut selected = Vec::new();
    let mut seen = HashSet::new();

    for query in names {
        let q = query.trim().to_ascii_lowercase();
        let exact: Vec<&CurseForgeInstance> = instances
            .iter()
            .filter(|inst| {
                let dir_name = inst
                    .instance_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                inst.name.to_ascii_lowercase() == q || dir_name == q
            })
            .collect();

        let matches: Vec<&CurseForgeInstance> = if !exact.is_empty() {
            exact
        } else {
            instances
                .iter()
                .filter(|inst| {
                    let dir_name = inst
                        .instance_dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    inst.name.to_ascii_lowercase().contains(&q) || dir_name.contains(&q)
                })
                .collect()
        };

        if matches.is_empty() {
            return Err(format!("No CurseForge modpack matching {query:?}."));
        }
        for inst in matches {
            if seen.insert(inst.instance_dir.clone()) {
                selected.push(inst.clone());
            }
        }
    }

    Ok(selected)
}

fn prompt(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    text: &str,
    default: &str,
) -> Result<String, String> {
    if default.is_empty() {
        write!(out, "{text}: ").map_err(|e| e.to_string())?;
    } else {
        write!(out, "{text} [{default}]: ").map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;

    let mut buf = String::new();
    let n = input.read_line(&mut buf).map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(default.to_string());
    }
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

fn prompt_yes_no(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    text: &str,
    default: bool,
) -> Result<bool, String> {
    let hint = if default { "Y/n" } else { "y/N" };
    loop {
        write!(out, "{text} [{hint}]: ").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;

        let mut buf = String::new();
        let n = input.read_line(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(default);
        }
        match buf.trim().to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => writeln!(out, "Please enter y or n.").map_err(|e| e.to_string())?,
        }
    }
}

fn cmd_list(out: &mut dyn Write, mc_dir: &Path, cf_dir: &Path) -> Result<i32, String> {
    writeln!(out, "Minecraft dir:  {}", mc_dir.display()).map_err(|e| e.to_string())?;
    writeln!(out, "CurseForge dir: {}\n", cf_dir.display()).map_err(|e| e.to_string())?;
    let instances = discover_instances(cf_dir);
    let state = load_state(mc_dir)?;
    write_instances_table(out, &instances, &state).map_err(|e| e.to_string())?;
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
pub fn run_interactive_with<R: BufRead, W: Write>(
    input: &mut R,
    out: &mut W,
    mc_dir: &Path,
    mut cf_dir: PathBuf,
    force: bool,
    dry_run: bool,
    importer: &dyn Fn(&CurseForgeInstance, &Path, &ImportOptions, Option<&Path>) -> Result<ImportResult, String>,
    syncer: &dyn Fn(&Path, &[String], bool, bool, bool, Option<&Path>) -> Result<Vec<ImportResult>, String>,
    remover: &dyn Fn(&Path, &str, bool, bool) -> Result<(SyncRecord, bool), String>,
) -> Result<i32, String> {
    writeln!(out, "=== CurseForge to Official Launcher Importer ===").map_err(|e| e.to_string())?;
    writeln!(out, "Minecraft dir:  {}", mc_dir.display()).map_err(|e| e.to_string())?;
    writeln!(out, "CurseForge dir: {}", cf_dir.display()).map_err(|e| e.to_string())?;

    if !cf_dir.is_dir() {
        writeln!(out, "\nCurseForge Instances directory was not found automatically.")
            .map_err(|e| e.to_string())?;
        let entered = prompt(
            input,
            out,
            "Enter path to CurseForge Instances folder (or blank to quit)",
            "",
        )?;
        if entered.is_empty() {
            return Ok(1);
        }
        cf_dir = detect_curseforge_instances_dir(Some(Path::new(&entered)));
    }

    loop {
        writeln!(out, "\nChoose an action:").map_err(|e| e.to_string())?;
        writeln!(out, "  1. Import a modpack").map_err(|e| e.to_string())?;
        writeln!(out, "  2. Sync imported modpacks").map_err(|e| e.to_string())?;
        writeln!(out, "  3. List CurseForge modpacks").map_err(|e| e.to_string())?;
        writeln!(out, "  4. Remove an imported profile").map_err(|e| e.to_string())?;
        writeln!(out, "  5. Exit").map_err(|e| e.to_string())?;

        let choice = prompt(input, out, "Selection", "1")?;

        let step_result: Result<Option<i32>, String> = (|| match choice.as_str() {
            "1" => {
                let instances = discover_instances(&cf_dir);
                if instances.is_empty() {
                    writeln!(out, "No CurseForge modpacks found in {}.", cf_dir.display())
                        .map_err(|e| e.to_string())?;
                    return Ok(None);
                }
                let state = load_state(mc_dir)?;
                writeln!(out).map_err(|e| e.to_string())?;
                write_instances_table(out, &instances, &state).map_err(|e| e.to_string())?;
                let pick = prompt(input, out, "\nEnter pack number (or 'all')", "")?;
                let selected: Vec<CurseForgeInstance> = if pick.eq_ignore_ascii_case("all") {
                    instances
                } else {
                    let idx: usize = pick
                        .parse()
                        .map_err(|_| format!("Invalid pack number: {pick:?}"))?;
                    if idx < 1 || idx > instances.len() {
                        writeln!(out, "Invalid pack number.").map_err(|e| e.to_string())?;
                        return Ok(None);
                    }
                    vec![instances[idx - 1].clone()]
                };

                let mode_ans = prompt(input, out, "Mode: (l)ink or (c)opy", "l")?;
                let mode = if mode_ans.to_ascii_lowercase().starts_with('c') {
                    ImportMode::Copy
                } else {
                    ImportMode::Link
                };

                let default_ram = if selected.len() == 1 {
                    selected[0]
                        .allocated_memory_mb
                        .map(|m| format!("{m}M"))
                        .unwrap_or_else(|| format!("{DEFAULT_RAM_MB}M"))
                } else {
                    format!("{DEFAULT_RAM_MB}M")
                };
                let ram_input = prompt(
                    input,
                    out,
                    "RAM allocation (e.g. 4G, 6144M; blank for pack default)",
                    "",
                )?;
                let ram_mb = if ram_input.is_empty() {
                    if selected.len() == 1 {
                        writeln!(out, "Using RAM: {default_ram}").map_err(|e| e.to_string())?;
                    }
                    None
                } else {
                    Some(parse_ram_arg(&ram_input)?)
                };

                let enable_icon =
                    prompt_yes_no(input, out, "Use modpack icon as launcher icon?", true)?;

                let options = ImportOptions {
                    mode,
                    ram_mb,
                    enable_icon,
                    custom_icon: None,
                    copy_dest: None,
                    profile_name: None,
                    force_launcher_running: force,
                    dry_run,
                    interactive: true,
                };

                for inst in &selected {
                    let res = importer(inst, mc_dir, &options, Some(&cf_dir))?;
                    write_result(out, &res).map_err(|e| e.to_string())?;
                }
                Ok(None)
            }
            "2" => {
                let results = syncer(mc_dir, &[], force, dry_run, true, Some(&cf_dir))?;
                if results.is_empty() {
                    writeln!(out, "No imported modpacks found to sync.")
                        .map_err(|e| e.to_string())?;
                } else {
                    for res in &results {
                        write_result(out, res).map_err(|e| e.to_string())?;
                    }
                }
                Ok(None)
            }
            "3" => {
                writeln!(out).map_err(|e| e.to_string())?;
                cmd_list(out, mc_dir, &cf_dir)?;
                Ok(None)
            }
            "4" => {
                let state = load_state(mc_dir)?;
                if state.is_empty() {
                    writeln!(out, "No imported profiles found.").map_err(|e| e.to_string())?;
                    return Ok(None);
                }
                let mut records: Vec<SyncRecord> = state.values().cloned().collect();
                records.sort_by_key(|r| r.profile_name.to_ascii_lowercase());
                writeln!(out).map_err(|e| e.to_string())?;
                for (i, rec) in records.iter().enumerate() {
                    writeln!(out, "  {}. {} ({})", i + 1, rec.profile_name, rec.mode)
                        .map_err(|e| e.to_string())?;
                }
                let pick = prompt(input, out, "Enter profile number to remove", "")?;
                let idx: usize = pick
                    .parse()
                    .map_err(|_| format!("Invalid selection: {pick:?}"))?;
                if idx < 1 || idx > records.len() {
                    writeln!(out, "Invalid selection.").map_err(|e| e.to_string())?;
                    return Ok(None);
                }
                let target = &records[idx - 1];
                let delete_copy = if target.mode == ImportMode::Copy.as_str() {
                    prompt_yes_no(
                        input,
                        out,
                        &format!("Also delete copied folder {}?", target.game_dir),
                        false,
                    )?
                } else {
                    false
                };
                let (removed, deleted) = remover(mc_dir, &target.profile_key, delete_copy, force)?;
                writeln!(out, "Removed profile '{}'.", removed.profile_name)
                    .map_err(|e| e.to_string())?;
                if deleted {
                    writeln!(out, "Deleted copied folder: {}", removed.game_dir)
                        .map_err(|e| e.to_string())?;
                }
                Ok(None)
            }
            "5" | "q" | "quit" | "exit" => {
                writeln!(out, "Goodbye!").map_err(|e| e.to_string())?;
                Ok(Some(0))
            }
            _ => {
                writeln!(out, "Please enter a number between 1 and 5.")
                    .map_err(|e| e.to_string())?;
                Ok(None)
            }
        })();

        match step_result {
            Ok(Some(code)) => return Ok(code),
            Ok(None) => {}
            Err(err) => {
                writeln!(out, "Error: {err}").map_err(|e| e.to_string())?;
            }
        }
    }
}

pub fn run(cli: Cli) -> i32 {
    let mc_dir = detect_minecraft_dir(cli.mc_dir.as_deref());
    let cf_dir = detect_curseforge_instances_dir(cli.cf_dir.as_deref());
    let mut stdout = io::stdout().lock();

    let result: Result<i32, String> = match cli.command {
        None => {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            run_interactive_with(
                &mut reader,
                &mut stdout,
                &mc_dir,
                cf_dir,
                cli.force,
                cli.dry_run,
                &import_instance,
                &sync_profiles,
                &remove_imported_profile,
            )
        }
        Some(Commands::List) => cmd_list(&mut stdout, &mc_dir, &cf_dir),
        Some(Commands::Import {
            packs,
            all,
            copy,
            dest,
            ram,
            no_icon,
            icon,
            name,
        }) => (|| {
            let instances = discover_instances(&cf_dir);
            if instances.is_empty() {
                return Err(format!("No CurseForge modpacks found in {}", cf_dir.display()));
            }
            let targets = select_instances(&instances, &packs, all)?;
            if targets.len() > 1 && (dest.is_some() || name.is_some()) {
                return Err(
                    "--dest and --name can only be used when importing a single modpack."
                        .to_string(),
                );
            }
            let ram_mb = match ram {
                Some(r) => Some(parse_ram_arg(&r)?),
                None => None,
            };
            let options = ImportOptions {
                mode: if copy {
                    ImportMode::Copy
                } else {
                    ImportMode::Link
                },
                ram_mb,
                enable_icon: !no_icon,
                custom_icon: icon,
                copy_dest: dest,
                profile_name: name,
                force_launcher_running: cli.force,
                dry_run: cli.dry_run,
                interactive: false,
            };
            for inst in &targets {
                let res = import_instance(inst, &mc_dir, &options, Some(&cf_dir))?;
                write_result(&mut stdout, &res).map_err(|e| e.to_string())?;
            }
            Ok(0)
        })(),
        Some(Commands::Sync { packs }) => (|| {
            let results = sync_profiles(
                &mc_dir,
                &packs,
                cli.force,
                cli.dry_run,
                false,
                Some(&cf_dir),
            )?;
            if results.is_empty() {
                writeln!(stdout, "No imported modpacks found to sync.")
                    .map_err(|e| e.to_string())?;
            } else {
                for res in &results {
                    write_result(&mut stdout, res).map_err(|e| e.to_string())?;
                }
            }
            Ok(0)
        })(),
        Some(Commands::Remove { pack, delete_copy }) => (|| {
            let (record, deleted_copy) =
                remove_imported_profile(&mc_dir, &pack, delete_copy, cli.force)?;
            writeln!(
                stdout,
                "Removed profile '{}' ({}).",
                record.profile_name, record.profile_key
            )
            .map_err(|e| e.to_string())?;
            if deleted_copy {
                writeln!(
                    stdout,
                    "Deleted copied instance folder: {}",
                    record.game_dir
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(0)
        })(),
    };

    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("Error: {err}");
            1
        }
    }
}
