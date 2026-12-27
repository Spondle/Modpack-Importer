//! Mod loader installation for Fabric, Quilt, NeoForge, and Forge.

use crate::launcher::{
    ensure_launcher_profiles_exists, read_launcher_profiles, write_launcher_profiles,
};
use crate::models::{LoaderType, ModLoaderInfo};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use tempfile::tempdir;

const USER_AGENT: &str = "modpack-importer/0.1.0";

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub status_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone)]
pub struct DownloadError {
    pub status: Option<u16>,
    pub message: String,
}

pub fn download_bytes(url: &str) -> Result<Vec<u8>, DownloadError> {
    let result = ureq::get(url)
        .set("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(30))
        .call();

    match result {
        Ok(resp) => {
            let mut buf = Vec::new();
            resp.into_reader()
                .read_to_end(&mut buf)
                .map_err(|e| DownloadError {
                    status: None,
                    message: format!("Failed to read response body: {e}"),
                })?;
            Ok(buf)
        }
        Err(ureq::Error::Status(code, resp)) => Err(DownloadError {
            status: Some(code),
            message: format!("HTTP {code} {}: {url}", resp.status_text()),
        }),
        Err(ureq::Error::Transport(t)) => Err(DownloadError {
            status: None,
            message: format!("Network error downloading {url}: {t}"),
        }),
    }
}

pub fn expected_version_ids(loader: &ModLoaderInfo) -> Vec<String> {
    let mc = &loader.mc_version;
    let ver = &loader.version;

    match loader.loader_type {
        LoaderType::Vanilla => vec![mc.clone()],
        LoaderType::Fabric => vec![format!("fabric-loader-{ver}-{mc}")],
        LoaderType::Quilt => vec![format!("quilt-loader-{ver}-{mc}")],
        LoaderType::NeoForge => vec![
            format!("neoforge-{ver}"),
            format!("forge-{mc}-{ver}"),
            format!("{mc}-forge-{ver}"),
        ],
        LoaderType::Forge => vec![
            format!("{mc}-forge-{ver}"),
            format!("{mc}-forge{mc}-{ver}"),
            format!("{mc}-Forge{ver}"),
            format!("{mc}-Forge{ver}-{mc}"),
        ],
    }
}

pub fn find_existing_version_id(mc_dir: &Path, loader: &ModLoaderInfo) -> Option<String> {
    let versions_dir = mc_dir.join("versions");
    for candidate in expected_version_ids(loader) {
        if versions_dir
            .join(&candidate)
            .join(format!("{candidate}.json"))
            .is_file()
        {
            return Some(candidate);
        }
    }
    None
}

pub fn build_installer_urls(loader: &ModLoaderInfo) -> Vec<String> {
    let mc = &loader.mc_version;
    let ver = &loader.version;

    match loader.loader_type {
        LoaderType::Fabric => vec![format!(
            "https://meta.fabricmc.net/v2/versions/loader/{mc}/{ver}/profile/json"
        )],
        LoaderType::Quilt => vec![format!(
            "https://meta.quiltmc.org/v3/versions/loader/{mc}/{ver}/profile/json"
        )],
        LoaderType::NeoForge => {
            let legacy = format!(
                "https://maven.neoforged.net/releases/net/neoforged/forge/{mc}-{ver}/forge-{mc}-{ver}-installer.jar"
            );
            let standard = format!(
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/{ver}/neoforge-{ver}-installer.jar"
            );
            if mc == "1.20.1" || ver.starts_with("47.1.") {
                vec![legacy, standard]
            } else {
                vec![standard]
            }
        }
        LoaderType::Forge => vec![
            format!(
                "https://maven.minecraftforge.net/net/minecraftforge/forge/{mc}-{ver}/forge-{mc}-{ver}-installer.jar"
            ),
            format!(
                "https://maven.minecraftforge.net/net/minecraftforge/forge/{mc}-{ver}-{mc}/forge-{mc}-{ver}-{mc}-installer.jar"
            ),
        ],
        LoaderType::Vanilla => Vec::new(),
    }
}

fn download_with_fallback(
    urls: &[String],
    downloader: &dyn Fn(&str) -> Result<Vec<u8>, DownloadError>,
) -> Result<(Vec<u8>, String), String> {
    let mut last_err = String::from("no URLs configured");
    for url in urls {
        match downloader(url) {
            Ok(bytes) => return Ok((bytes, url.clone())),
            Err(err) => {
                if let Some(code) = err.status {
                    if code != 404 {
                        return Err(format!("HTTP error {code} downloading {url}: {}", err.message));
                    }
                }
                last_err = err.message;
            }
        }
    }
    Err(format!(
        "Failed to download loader from any URL ({}): {last_err}",
        urls.join(", ")
    ))
}

fn snapshot_version_dirs(mc_dir: &Path) -> HashSet<String> {
    let versions_dir = mc_dir.join("versions");
    let Ok(entries) = fs::read_dir(&versions_dir) else {
        return HashSet::new();
    };
    let mut result = HashSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if path.join(format!("{name}.json")).is_file() {
                    result.insert(name.to_string());
                }
            }
        }
    }
    result
}

fn cleanup_stray_profiles(mc_dir: &Path, pre_existing: &HashSet<String>) -> Result<(), String> {
    let mut data = read_launcher_profiles(mc_dir)?;
    let mut removed = false;

    if let Some(profiles) = data
        .as_object_mut()
        .and_then(|o| o.get_mut("profiles"))
        .and_then(|v| v.as_object_mut())
    {
        let keys: Vec<String> = profiles.keys().cloned().collect();
        for key in keys {
            if pre_existing.contains(&key) {
                continue;
            }
            let lower = key.to_ascii_lowercase();
            if lower.starts_with("forge") || lower.starts_with("neoforge") {
                profiles.remove(&key);
                removed = true;
            }
        }
    }

    if removed {
        write_launcher_profiles(mc_dir, &data)?;
    }
    Ok(())
}

fn install_meta_json_loader(
    mc_dir: &Path,
    loader: &ModLoaderInfo,
    downloader: &dyn Fn(&str) -> Result<Vec<u8>, DownloadError>,
) -> Result<String, String> {
    let urls = build_installer_urls(loader);
    let (raw_bytes, url) = download_with_fallback(&urls, downloader)?;
    let profile_json: Value = serde_json::from_slice(&raw_bytes)
        .map_err(|e| format!("Invalid profile JSON from {url}: {e}"))?;

    let version_id = profile_json
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Profile JSON from {url} is missing a valid 'id' field."))?
        .to_string();

    let version_dir = mc_dir.join("versions").join(&version_id);
    fs::create_dir_all(&version_dir)
        .map_err(|e| format!("Failed to create {}: {e}", version_dir.display()))?;
    let mut formatted = serde_json::to_string_pretty(&profile_json)
        .map_err(|e| format!("Failed to serialize profile JSON: {e}"))?;
    formatted.push('\n');
    fs::write(version_dir.join(format!("{version_id}.json")), formatted)
        .map_err(|e| format!("Failed to write version JSON: {e}"))?;

    Ok(version_id)
}

fn detect_new_version_id(
    mc_dir: &Path,
    loader: &ModLoaderInfo,
    before_versions: &HashSet<String>,
) -> Option<String> {
    if let Some(existing) = find_existing_version_id(mc_dir, loader) {
        return Some(existing);
    }
    let after = snapshot_version_dirs(mc_dir);
    let mut created: Vec<String> = after.difference(before_versions).cloned().collect();
    created.sort();
    created.into_iter().next()
}

fn run_command_default(program: &Path, args: &[String], capture: bool) -> Result<CmdOutput, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    // Run installer JARs from their own temp directory so Forge/NeoForge
    // `*-installer.jar.log` files don't clutter the user's working directory.
    if args.first().map(String::as_str) == Some("-jar") {
        if let Some(jar_dir) = args.get(1).and_then(|p| Path::new(p).parent()) {
            if jar_dir.is_dir() {
                cmd.current_dir(jar_dir);
            }
        }
    }
    if capture {
        let out = cmd
            .output()
            .map_err(|e| format!("Failed to run {}: {e}", program.display()))?;
        Ok(CmdOutput {
            status_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    } else {
        let status = cmd
            .status()
            .map_err(|e| format!("Failed to run {}: {e}", program.display()))?;
        Ok(CmdOutput {
            status_code: status.code().unwrap_or(-1),
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

fn install_jar_loader(
    mc_dir: &Path,
    loader: &ModLoaderInfo,
    java_path: Option<&Path>,
    interactive: bool,
    downloader: &dyn Fn(&str) -> Result<Vec<u8>, DownloadError>,
    runner: &dyn Fn(&Path, &[String], bool) -> Result<CmdOutput, String>,
) -> Result<String, String> {
    let java = java_path.ok_or_else(|| {
        format!(
            "Java is required to install {}, but no Java executable was found. \
             Install Java (or launch Minecraft once so Mojang's bundled runtime exists) and retry.",
            loader.display_name()
        )
    })?;

    ensure_launcher_profiles_exists(mc_dir)?;
    let pre_existing_profiles: HashSet<String> = read_launcher_profiles(mc_dir)?
        .get("profiles")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let before_versions = snapshot_version_dirs(mc_dir);

    let urls = build_installer_urls(loader);
    let (jar_bytes, _) = download_with_fallback(&urls, downloader)?;

    let tmp = tempdir().map_err(|e| format!("Failed to create temp directory: {e}"))?;
    let jar_path = tmp
        .path()
        .join(format!("{}-installer.jar", loader.loader_type.as_str()));
    fs::write(&jar_path, &jar_bytes)
        .map_err(|e| format!("Failed to write installer JAR: {e}"))?;

    let attempts: &[&str] = if loader.loader_type == LoaderType::NeoForge {
        &["--install-client", "--installClient"]
    } else {
        &["--installClient"]
    };

    let mut last_stderr = String::new();
    let mut detected = None;

    for flag in attempts {
        let args = vec![
            "-jar".to_string(),
            jar_path.to_string_lossy().into_owned(),
            (*flag).to_string(),
            mc_dir.to_string_lossy().into_owned(),
        ];
        let out = runner(java, &args, true)?;
        let maybe_vid = detect_new_version_id(mc_dir, loader, &before_versions);
        if out.status_code == 0 && maybe_vid.is_some() {
            detected = maybe_vid;
            break;
        }
        let stderr = out.stderr.trim();
        last_stderr = if stderr.is_empty() {
            out.stdout.trim().to_string()
        } else {
            stderr.to_string()
        };
    }

    if detected.is_none() && interactive {
        println!(
            "Headless install for {} did not complete. Launching the installer GUI — \
             please install the client into: {}",
            loader.display_name(),
            mc_dir.display()
        );
        let args = vec!["-jar".to_string(), jar_path.to_string_lossy().into_owned()];
        let _ = runner(java, &args, false)?;
        detected = detect_new_version_id(mc_dir, loader, &before_versions);
    }

    let version_id = detected.ok_or_else(|| {
        let detail = if last_stderr.is_empty() {
            String::new()
        } else {
            let truncated: String = last_stderr.chars().take(500).collect();
            format!("\nInstaller output:\n{truncated}")
        };
        format!(
            "Failed to install {} headlessly.{detail}\n\
             For older Forge versions, re-run in interactive mode (or run the \
             official installer GUI manually) and then retry the import.",
            loader.display_name()
        )
    })?;

    cleanup_stray_profiles(mc_dir, &pre_existing_profiles)?;
    Ok(version_id)
}

pub fn install_loader(
    mc_dir: &Path,
    loader: &ModLoaderInfo,
    java_path: Option<&Path>,
    interactive: bool,
    dry_run: bool,
) -> Result<(String, bool), String> {
    install_loader_with(
        mc_dir,
        loader,
        java_path,
        interactive,
        dry_run,
        &download_bytes,
        &run_command_default,
    )
}

pub fn install_loader_with(
    mc_dir: &Path,
    loader: &ModLoaderInfo,
    java_path: Option<&Path>,
    interactive: bool,
    dry_run: bool,
    downloader: &dyn Fn(&str) -> Result<Vec<u8>, DownloadError>,
    runner: &dyn Fn(&Path, &[String], bool) -> Result<CmdOutput, String>,
) -> Result<(String, bool), String> {
    if let Some(existing) = find_existing_version_id(mc_dir, loader) {
        return Ok((existing, false));
    }

    if loader.loader_type == LoaderType::Vanilla {
        return Ok((loader.mc_version.clone(), false));
    }

    if dry_run {
        let predicted = expected_version_ids(loader)
            .into_iter()
            .next()
            .unwrap_or_else(|| loader.display_name());
        return Ok((predicted, true));
    }

    let version_id = match loader.loader_type {
        LoaderType::Fabric | LoaderType::Quilt => {
            install_meta_json_loader(mc_dir, loader, downloader)?
        }
        LoaderType::NeoForge | LoaderType::Forge => {
            install_jar_loader(mc_dir, loader, java_path, interactive, downloader, runner)?
        }
        LoaderType::Vanilla => loader.mc_version.clone(),
    };

    Ok((version_id, true))
}
