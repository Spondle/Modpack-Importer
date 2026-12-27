//! Cross-platform path and Java runtime detection utilities.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const PREFERRED_RUNTIMES: &[&str] = &[
    "java-runtime-delta",
    "java-runtime-gamma",
    "java-runtime-beta",
    "java-runtime-alpha",
    "jre-legacy",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
}

pub fn current_os() -> TargetOs {
    if cfg!(target_os = "windows") {
        TargetOs::Windows
    } else if cfg!(target_os = "macos") {
        TargetOs::MacOs
    } else {
        TargetOs::Linux
    }
}

pub fn user_home_dir() -> PathBuf {
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home);
    }
    if let Some(profile) = env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(profile);
    }
    if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
        let mut combined = PathBuf::from(drive);
        combined.push(path);
        return combined;
    }
    PathBuf::from(".")
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        return user_home_dir();
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        return user_home_dir().join(rest);
    }
    path.to_path_buf()
}

pub fn resolve_path(path: &Path) -> PathBuf {
    let expanded = expand_tilde(path);
    fs::canonicalize(&expanded).unwrap_or(expanded)
}

pub fn detect_minecraft_dir(override_path: Option<&Path>) -> PathBuf {
    let appdata = env::var_os("APPDATA").map(PathBuf::from);
    let home = user_home_dir();
    detect_minecraft_dir_for(override_path, current_os(), appdata.as_deref(), &home)
}

pub fn detect_minecraft_dir_for(
    override_path: Option<&Path>,
    os: TargetOs,
    appdata: Option<&Path>,
    home: &Path,
) -> PathBuf {
    if let Some(p) = override_path {
        return resolve_path(p);
    }

    match os {
        TargetOs::Windows => {
            if let Some(ad) = appdata.filter(|p| !p.as_os_str().is_empty()) {
                ad.join(".minecraft")
            } else {
                home.join("AppData").join("Roaming").join(".minecraft")
            }
        }
        TargetOs::MacOs => home
            .join("Library")
            .join("Application Support")
            .join("minecraft"),
        TargetOs::Linux => {
            let native = home.join(".minecraft");
            if native.exists() {
                return native;
            }
            let flatpak = home
                .join(".var")
                .join("app")
                .join("com.mojang.Minecraft")
                .join(".minecraft");
            if flatpak.exists() {
                return flatpak;
            }
            native
        }
    }
}

pub fn detect_curseforge_instances_dir(override_path: Option<&Path>) -> PathBuf {
    let userprofile = env::var_os("USERPROFILE").map(PathBuf::from);
    let home = user_home_dir();
    detect_curseforge_instances_dir_for(
        override_path,
        current_os(),
        userprofile.as_deref(),
        &home,
    )
}

pub fn detect_curseforge_instances_dir_for(
    override_path: Option<&Path>,
    os: TargetOs,
    userprofile: Option<&Path>,
    home: &Path,
) -> PathBuf {
    if let Some(p) = override_path {
        let resolved = resolve_path(p);
        let nested_mc = resolved.join("minecraft").join("Instances");
        if nested_mc.is_dir() {
            return nested_mc;
        }
        let nested = resolved.join("Instances");
        if nested.is_dir() {
            return nested;
        }
        return resolved;
    }

    let candidates: Vec<PathBuf> = match os {
        TargetOs::Windows => {
            let profile = userprofile.unwrap_or(home);
            vec![
                home.join("curseforge").join("minecraft").join("Instances"),
                profile
                    .join("curseforge")
                    .join("minecraft")
                    .join("Instances"),
                home.join("Documents")
                    .join("curseforge")
                    .join("minecraft")
                    .join("Instances"),
            ]
        }
        TargetOs::MacOs => vec![
            home.join("Documents")
                .join("curseforge")
                .join("minecraft")
                .join("Instances"),
            home.join("curseforge").join("minecraft").join("Instances"),
        ],
        TargetOs::Linux => vec![
            home.join("curseforge").join("minecraft").join("Instances"),
            home.join("Documents")
                .join("curseforge")
                .join("minecraft")
                .join("Instances"),
            home.join(".var")
                .join("app")
                .join("com.curseforge.CurseForge")
                .join("data")
                .join("curseforge")
                .join("minecraft")
                .join("Instances"),
        ],
    };

    for candidate in &candidates {
        if candidate.is_dir() {
            return candidate.clone();
        }
    }

    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| home.join("curseforge").join("minecraft").join("Instances"))
}

fn java_bin_name(os: TargetOs) -> &'static str {
    if os == TargetOs::Windows {
        "java.exe"
    } else {
        "java"
    }
}

fn find_in_dir_recursive(dir: &Path, java_bin: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("bin") {
                let candidate = path.join(java_bin);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            subdirs.push(path);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        if let Some(found) = find_in_dir_recursive(&sub, java_bin) {
            return Some(found);
        }
    }
    None
}

fn search_runtime_root(runtime_root: &Path, java_bin: &str) -> Option<PathBuf> {
    if !runtime_root.is_dir() {
        return None;
    }

    let mut ordered: Vec<PathBuf> = Vec::new();
    for name in PREFERRED_RUNTIMES {
        let candidate = runtime_root.join(name);
        if candidate.is_dir() {
            ordered.push(candidate);
        }
    }

    if let Ok(entries) = fs::read_dir(runtime_root) {
        let mut extras: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && !ordered.contains(p))
            .collect();
        extras.sort();
        ordered.extend(extras);
    }

    for rt_dir in ordered {
        if let Some(found) = find_in_dir_recursive(&rt_dir, java_bin) {
            return Some(found);
        }
    }
    None
}

fn find_java_on_path(os: TargetOs) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    let bin = java_bin_name(os);
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn find_java_executable(
    mc_dir: Option<&Path>,
    cf_instances_dir: Option<&Path>,
) -> Option<PathBuf> {
    let os = current_os();
    let on_path = find_java_on_path(os);
    find_java_executable_with(mc_dir, cf_instances_dir, os, on_path)
}

pub fn find_java_executable_with(
    mc_dir: Option<&Path>,
    cf_instances_dir: Option<&Path>,
    os: TargetOs,
    path_java: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(java) = path_java {
        return Some(java);
    }

    let java_bin = java_bin_name(os);
    let mut search_roots: Vec<PathBuf> = Vec::new();

    if let Some(mc) = mc_dir {
        search_roots.push(mc.join("runtime"));
    }
    if os == TargetOs::Windows {
        search_roots.push(PathBuf::from(
            "C:/Program Files (x86)/Minecraft Launcher/runtime",
        ));
    }
    if let Some(cf) = cf_instances_dir {
        if let Some(parent) = cf.parent() {
            search_roots.push(parent.join("Install").join("runtime"));
        }
    }

    for root in search_roots {
        if let Some(found) = search_runtime_root(&root, java_bin) {
            return Some(found);
        }
    }

    None
}

pub fn safe_folder_name(name: &str) -> String {
    let filtered: String = name
        .chars()
        .filter(|&c| {
            !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && c >= ' '
        })
        .collect();

    let mut collapsed = String::new();
    let mut prev_ws = false;
    for ch in filtered.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
    }

    let trimmed = collapsed.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        "modpack".to_string()
    } else {
        trimmed.to_string()
    }
}
