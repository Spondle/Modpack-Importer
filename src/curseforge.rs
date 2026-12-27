//! Parser for locally installed CurseForge Minecraft instances.

use crate::models::{CurseForgeInstance, LoaderType, ModLoaderInfo};
use crate::paths::resolve_path;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

pub const INSTANCE_JSON_NAME: &str = "minecraftinstance.json";

fn strip_mc_prefix(version: &str, mc_version: &str) -> String {
    if !mc_version.is_empty() {
        let prefix = format!("{mc_version}-");
        if let Some(rest) = version.strip_prefix(&prefix) {
            return rest.to_string();
        }
    }
    version.to_string()
}

pub fn parse_loader(
    base_mod_loader: Option<&Value>,
    mc_version: &str,
) -> Result<ModLoaderInfo, String> {
    let Some(obj) = base_mod_loader.and_then(|v| v.as_object()) else {
        return Ok(ModLoaderInfo {
            loader_type: LoaderType::Vanilla,
            version: String::new(),
            mc_version: mc_version.to_string(),
            raw_name: String::new(),
        });
    };

    let raw_name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let lower = raw_name.to_ascii_lowercase();
    let cf_type = obj.get("type").and_then(|v| v.as_i64());

    // Check NeoForge BEFORE Forge because "forge" is a substring of "neoforge".
    let (loader_type, prefix) = if lower.starts_with("neoforge") || cf_type == Some(6) {
        (LoaderType::NeoForge, "neoforge-")
    } else if lower.starts_with("forge") || cf_type == Some(1) {
        (LoaderType::Forge, "forge-")
    } else if lower.starts_with("fabric") || cf_type == Some(4) {
        (LoaderType::Fabric, "fabric-")
    } else if lower.starts_with("quilt") || cf_type == Some(5) {
        (LoaderType::Quilt, "quilt-")
    } else {
        return Err(format!(
            "Unsupported mod loader in CurseForge instance: name={raw_name:?}, type={cf_type:?}"
        ));
    };

    let effective_mc = obj
        .get("minecraftVersion")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(mc_version.trim())
        .to_string();

    let raw_version = obj
        .get("forgeVersion")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let version = if let Some(v) = raw_version {
        v.to_string()
    } else if lower.starts_with(prefix) {
        raw_name[prefix.len()..].trim().to_string()
    } else {
        raw_name.clone()
    };

    let version = strip_mc_prefix(&version, &effective_mc);

    Ok(ModLoaderInfo {
        loader_type,
        version,
        mc_version: effective_mc,
        raw_name,
    })
}

fn read_json_object(path: &Path) -> Result<serde_json::Map<String, Value>, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("Invalid JSON in {}: {e}", path.display()))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(format!("Expected JSON object in {}", path.display())),
    }
}

pub fn load_instance(instance_dir: &Path) -> Result<CurseForgeInstance, String> {
    let resolved_dir = resolve_path(instance_dir);
    let json_path = resolved_dir.join(INSTANCE_JSON_NAME);
    if !json_path.is_file() {
        return Err(format!(
            "No {INSTANCE_JSON_NAME} found in {}",
            resolved_dir.display()
        ));
    }

    let data = read_json_object(&json_path)?;

    let fallback_name = resolved_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("modpack");
    let name = data
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    let mut mc_version = data
        .get("gameVersion")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();

    let base_mod_loader = data.get("baseModLoader").filter(|v| v.is_object());
    let loader = parse_loader(base_mod_loader, &mc_version)?;
    if mc_version.is_empty() {
        mc_version = loader.mc_version.clone();
    }

    // Memory allocation (CurseForge uses `isMemoryOverride`; keep `overrideMemory` fallback)
    let override_memory = data
        .get("isMemoryOverride")
        .or_else(|| data.get("overrideMemory"))
        .and_then(|v| v.as_bool());
    let raw_memory = data.get("allocatedMemory").and_then(|v| v.as_f64());
    let allocated_memory_mb = match (override_memory, raw_memory) {
        (Some(false), _) => None,
        (_, Some(m)) if m > 0.0 => Some(m as u32),
        _ => None,
    };

    // Installed modpack metadata (thumbnail & version tracking)
    let mut thumbnail_url = None;
    let mut pack_id = None;
    let mut pack_file_id = None;
    let mut pack_version_name = None;

    if let Some(modpack) = data.get("installedModpack").and_then(|v| v.as_object()) {
        thumbnail_url = modpack
            .get("thumbnailUrl")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        pack_id = modpack.get("addonID").and_then(|v| v.as_i64());

        if let Some(installed_file) = modpack.get("installedFile").and_then(|v| v.as_object()) {
            pack_file_id = installed_file.get("id").and_then(|v| v.as_i64());
            pack_version_name = installed_file
                .get("displayName")
                .or_else(|| installed_file.get("fileName"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }

    // Optional profile image (CurseForge may store either a local path or a remote HTTPS URL)
    let mut profile_image_path = None;
    if let Some(s) = data
        .get("profileImagePath")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            if thumbnail_url.is_none() {
                thumbnail_url = Some(s.to_string());
            }
        } else {
            let p = PathBuf::from(s);
            profile_image_path = Some(if p.is_absolute() {
                p
            } else {
                resolved_dir.join(p)
            });
        }
    }

    Ok(CurseForgeInstance {
        name,
        instance_dir: resolved_dir,
        mc_version,
        loader,
        allocated_memory_mb,
        thumbnail_url,
        profile_image_path,
        pack_id,
        pack_file_id,
        pack_version_name,
    })
}

pub fn discover_instances(instances_dir: &Path) -> Vec<CurseForgeInstance> {
    if !instances_dir.is_dir() {
        return Vec::new();
    }

    let Ok(entries) = fs::read_dir(instances_dir) else {
        return Vec::new();
    };

    let mut instances = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !path.join(INSTANCE_JSON_NAME).is_file() {
            continue;
        }
        match load_instance(&path) {
            Ok(inst) => instances.push(inst),
            Err(err) => {
                eprintln!(
                    "Warning: skipping invalid instance {}: {err}",
                    path.display()
                );
            }
        }
    }

    instances.sort_by_key(|a| a.name.to_ascii_lowercase());
    instances
}
