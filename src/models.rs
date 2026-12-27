//! Core data models for CurseForge modpack importing and syncing.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderType {
    Forge,
    NeoForge,
    Fabric,
    Quilt,
    Vanilla,
}

impl LoaderType {
    pub fn as_str(&self) -> &'static str {
        match self {
            LoaderType::Forge => "forge",
            LoaderType::NeoForge => "neoforge",
            LoaderType::Fabric => "fabric",
            LoaderType::Quilt => "quilt",
            LoaderType::Vanilla => "vanilla",
        }
    }

    pub fn from_str_name(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "forge" => Ok(LoaderType::Forge),
            "neoforge" => Ok(LoaderType::NeoForge),
            "fabric" => Ok(LoaderType::Fabric),
            "quilt" => Ok(LoaderType::Quilt),
            "vanilla" => Ok(LoaderType::Vanilla),
            other => Err(format!("Unsupported loader type: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportMode {
    Link,
    Copy,
}

impl ImportMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ImportMode::Link => "link",
            ImportMode::Copy => "copy",
        }
    }

    pub fn from_str_name(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "link" => Ok(ImportMode::Link),
            "copy" => Ok(ImportMode::Copy),
            other => Err(format!("Unsupported import mode: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModLoaderInfo {
    pub loader_type: LoaderType,
    pub version: String,
    pub mc_version: String,
    pub raw_name: String,
}

impl ModLoaderInfo {
    pub fn display_name(&self) -> String {
        if self.loader_type == LoaderType::Vanilla {
            return "vanilla".to_string();
        }
        if self.version.is_empty() {
            self.loader_type.as_str().to_string()
        } else {
            format!("{}-{}", self.loader_type.as_str(), self.version)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurseForgeInstance {
    pub name: String,
    pub instance_dir: PathBuf,
    pub mc_version: String,
    pub loader: ModLoaderInfo,
    pub allocated_memory_mb: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub profile_image_path: Option<PathBuf>,
    pub pack_id: Option<i64>,
    pub pack_file_id: Option<i64>,
    pub pack_version_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub mode: ImportMode,
    pub ram_mb: Option<u32>,
    pub enable_icon: bool,
    pub custom_icon: Option<PathBuf>,
    pub copy_dest: Option<PathBuf>,
    pub profile_name: Option<String>,
    pub force_launcher_running: bool,
    pub dry_run: bool,
    pub interactive: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            mode: ImportMode::Link,
            ram_mb: None,
            enable_icon: true,
            custom_icon: None,
            copy_dest: None,
            profile_name: None,
            force_launcher_running: false,
            dry_run: false,
            interactive: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRecord {
    pub profile_key: String,
    pub profile_name: String,
    pub source_instance_dir: String,
    pub game_dir: String,
    pub mode: String,
    pub mc_version: String,
    pub loader_type: String,
    #[serde(default)]
    pub loader_version: String,
    pub last_version_id: String,
    pub pack_file_id: Option<i64>,
    pub ram_mb: u32,
    #[serde(default)]
    pub ram_overridden: bool,
    #[serde(default = "default_true")]
    pub icon_enabled: bool,
    pub custom_icon_path: Option<String>,
    #[serde(default)]
    pub synced_at: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub profile_key: String,
    pub profile_name: String,
    pub game_dir: PathBuf,
    pub version_id: String,
    pub mode: ImportMode,
    pub ram_mb: u32,
    pub icon_applied: bool,
    pub loader_installed: bool,
    pub changes: Vec<String>,
    pub warnings: Vec<String>,
}
