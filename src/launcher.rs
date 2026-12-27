//! Official Minecraft Launcher profile management and importer sync state.

use crate::models::SyncRecord;
use crate::paths::{current_os, resolve_path, TargetOs};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::NamedTempFile;

pub const DEFAULT_RAM_MB: u32 = 4096;
pub const MIN_RAM_MB: u32 = 512;
pub const LAUNCHER_PROFILES_FILENAME: &str = "launcher_profiles.json";
pub const STATE_FILENAME: &str = ".cf_importer_state.json";

#[derive(Debug, Serialize, Deserialize)]
struct StateFile {
    version: u32,
    profiles: HashMap<String, SyncRecord>,
}

fn utc_now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn is_minecraft_launcher_running() -> bool {
    is_minecraft_launcher_running_with(current_os(), &|program, args| {
        let output = Command::new(program).args(args).output().ok()?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    })
}

pub fn is_minecraft_launcher_running_with(
    os: TargetOs,
    runner: &dyn Fn(&str, &[&str]) -> Option<String>,
) -> bool {
    match os {
        TargetOs::Windows => {
            let Some(stdout) = runner("tasklist", &["/FO", "CSV", "/NH"]) else {
                return false;
            };
            let lower = stdout.to_ascii_lowercase();
            lower.contains("\"minecraft.exe\"") || lower.contains("\"minecraftlauncher.exe\"")
        }
        TargetOs::MacOs | TargetOs::Linux => {
            let Some(stdout) = runner("ps", &["-eo", "comm="]) else {
                return false;
            };
            stdout.lines().any(|line| {
                let name = line.trim().to_ascii_lowercase();
                matches!(
                    name.as_str(),
                    "minecraft-launcher" | "minecraft launcher" | "minecraft"
                )
            })
        }
    }
}

pub fn build_java_args(ram_mb: u32) -> String {
    format!(
        "-Xmx{ram_mb}M -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC \
         -XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 \
         -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M"
    )
}

pub fn parse_ram_arg(value: &str) -> Result<u32, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Invalid RAM value: {value:?}. Examples: 4G, 6GB, 6144M."
        ));
    }

    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_part = &trimmed[..split_idx];
    let unit_part = trimmed[split_idx..].trim().to_ascii_lowercase();

    if num_part.is_empty() || num_part.starts_with('-') {
        return Err(format!(
            "Invalid RAM value: {value:?}. Examples: 4G, 6GB, 6144M."
        ));
    }

    let amount: f64 = num_part
        .parse()
        .map_err(|_| format!("Invalid RAM value: {value:?}. Examples: 4G, 6GB, 6144M."))?;
    if !amount.is_finite() || amount <= 0.0 {
        return Err(format!(
            "Invalid RAM value: {value:?}. Examples: 4G, 6GB, 6144M."
        ));
    }

    let mb_float = match unit_part.as_str() {
        "" | "m" | "mb" => amount,
        "g" | "gb" => amount * 1024.0,
        _ => {
            return Err(format!(
                "Invalid RAM value: {value:?}. Examples: 4G, 6GB, 6144M."
            ));
        }
    };

    let mb = mb_float.round() as u32;
    if mb < MIN_RAM_MB {
        return Err(format!(
            "RAM value must be at least {MIN_RAM_MB} MB (got {mb} MB)."
        ));
    }

    Ok(mb)
}

pub fn make_profile_key(instance_name: &str, source_instance_dir: &Path) -> String {
    let mut slug = String::new();
    let mut prev_underscore = false;
    for ch in instance_name.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_underscore = false;
        } else if !prev_underscore && !slug.is_empty() {
            slug.push('_');
            prev_underscore = true;
        }
    }
    let slug = slug.trim_end_matches('_');
    let slug = if slug.len() > 32 {
        slug[..32].trim_end_matches('_')
    } else {
        slug
    };
    let slug = if slug.is_empty() { "pack" } else { slug };

    let resolved = resolve_path(source_instance_dir);
    let mut hasher = Sha1::new();
    hasher.update(resolved.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let hex_prefix: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("cf_{slug}_{hex_prefix}")
}

fn atomic_write_json<T: Serialize>(path: &Path, data: &T) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;

    let mut content = serde_json::to_string_pretty(data)
        .map_err(|e| format!("Failed to serialize JSON: {e}"))?;
    content.push('\n');

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("Failed to create temp file in {}: {e}", parent.display()))?;
    tmp.write_all(content.as_bytes())
        .map_err(|e| format!("Failed to write temp file: {e}"))?;
    tmp.flush()
        .map_err(|e| format!("Failed to flush temp file: {e}"))?;
    tmp.persist(path)
        .map_err(|e| format!("Failed to replace {}: {}", path.display(), e.error))?;
    Ok(())
}

pub fn ensure_launcher_profiles_exists(mc_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(mc_dir)
        .map_err(|e| format!("Failed to create directory {}: {e}", mc_dir.display()))?;
    let profiles_path = mc_dir.join(LAUNCHER_PROFILES_FILENAME);
    if !profiles_path.exists() {
        let minimal = json!({
            "profiles": {},
            "settings": {},
            "version": 3
        });
        atomic_write_json(&profiles_path, &minimal)?;
    }
    Ok(profiles_path)
}

pub fn read_launcher_profiles(mc_dir: &Path) -> Result<Value, String> {
    let profiles_path = mc_dir.join(LAUNCHER_PROFILES_FILENAME);
    if !profiles_path.is_file() {
        return Ok(json!({
            "profiles": {},
            "settings": {},
            "version": 3
        }));
    }

    let raw = fs::read_to_string(&profiles_path)
        .map_err(|e| format!("Failed to read {}: {e}", profiles_path.display()))?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut data: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("Invalid JSON in {}: {e}", profiles_path.display()))?;

    let obj = data
        .as_object_mut()
        .ok_or_else(|| format!("Expected JSON object in {}", profiles_path.display()))?;
    if !obj.get("profiles").map(|v| v.is_object()).unwrap_or(false) {
        obj.insert("profiles".to_string(), Value::Object(Map::new()));
    }
    Ok(data)
}

pub fn write_launcher_profiles(mc_dir: &Path, data: &Value) -> Result<Option<PathBuf>, String> {
    let profiles_path = mc_dir.join(LAUNCHER_PROFILES_FILENAME);
    let backup_path = if profiles_path.is_file() {
        let backup = mc_dir.join(format!("{LAUNCHER_PROFILES_FILENAME}.bak"));
        fs::copy(&profiles_path, &backup)
            .map_err(|e| format!("Failed to back up {}: {e}", profiles_path.display()))?;
        Some(backup)
    } else {
        None
    };

    atomic_write_json(&profiles_path, data)?;
    Ok(backup_path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconUpdate<'a> {
    Keep,
    Set(&'a str),
    Remove,
}

pub fn upsert_profile(
    mc_dir: &Path,
    profile_key: &str,
    name: &str,
    version_id: &str,
    game_dir: &Path,
    ram_mb: u32,
    icon_update: IconUpdate<'_>,
) -> Result<Option<PathBuf>, String> {
    let mut data = read_launcher_profiles(mc_dir)?;
    let profiles = data
        .as_object_mut()
        .ok_or("launcher_profiles.json root must be an object")?
        .entry("profiles")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("launcher_profiles.json 'profiles' must be an object")?;

    let mut profile = profiles
        .get(profile_key)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let now_iso = utc_now_iso();
    profile.insert("name".to_string(), Value::String(name.to_string()));
    profile.insert("type".to_string(), Value::String("custom".to_string()));
    profile.insert(
        "lastVersionId".to_string(),
        Value::String(version_id.to_string()),
    );
    profile.insert(
        "gameDir".to_string(),
        Value::String(game_dir.to_string_lossy().into_owned()),
    );
    profile.insert("javaArgs".to_string(), Value::String(build_java_args(ram_mb)));

    if !profile.contains_key("created") {
        profile.insert("created".to_string(), Value::String(now_iso.clone()));
    }
    if !profile.contains_key("lastUsed") {
        profile.insert("lastUsed".to_string(), Value::String(now_iso));
    }

    match icon_update {
        IconUpdate::Set(uri) => {
            profile.insert("icon".to_string(), Value::String(uri.to_string()));
        }
        IconUpdate::Remove => {
            if profile
                .get("icon")
                .and_then(|v| v.as_str())
                .map(|s| s.starts_with("data:image/"))
                .unwrap_or(false)
            {
                profile.remove("icon");
            }
        }
        IconUpdate::Keep => {}
    }

    profiles.insert(profile_key.to_string(), Value::Object(profile));
    write_launcher_profiles(mc_dir, &data)
}

pub fn remove_profile(mc_dir: &Path, profile_key: &str) -> Result<bool, String> {
    let profiles_path = mc_dir.join(LAUNCHER_PROFILES_FILENAME);
    if !profiles_path.is_file() {
        return Ok(false);
    }
    let mut data = read_launcher_profiles(mc_dir)?;
    let removed = data
        .as_object_mut()
        .and_then(|obj| obj.get_mut("profiles"))
        .and_then(|v| v.as_object_mut())
        .map(|profiles| profiles.remove(profile_key).is_some())
        .unwrap_or(false);

    if removed {
        write_launcher_profiles(mc_dir, &data)?;
    }
    Ok(removed)
}

pub fn load_state(mc_dir: &Path) -> Result<HashMap<String, SyncRecord>, String> {
    let state_path = mc_dir.join(STATE_FILENAME);
    if !state_path.is_file() {
        return Ok(HashMap::new());
    }
    let raw = fs::read_to_string(&state_path)
        .map_err(|e| format!("Failed to read {}: {e}", state_path.display()))?;
    let parsed: StateFile = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid JSON in {}: {e}", state_path.display()))?;
    Ok(parsed.profiles)
}

pub fn save_state(mc_dir: &Path, state: &HashMap<String, SyncRecord>) -> Result<(), String> {
    let payload = StateFile {
        version: 1,
        profiles: state.clone(),
    };
    atomic_write_json(&mc_dir.join(STATE_FILENAME), &payload)
}
