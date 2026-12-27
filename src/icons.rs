//! Modpack icon fetching, resizing, and Base64 PNG Data URI encoding.

use crate::models::CurseForgeInstance;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use image::imageops::{overlay, FilterType};
use image::{ImageFormat, RgbaImage};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::Duration;

pub const ICON_SIZE: u32 = 128;
const USER_AGENT: &str = "modpack-importer/0.1.0";

pub fn image_bytes_to_data_uri(raw_bytes: &[u8]) -> Result<String, String> {
    let img = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("Failed to decode image: {e}"))?;
    let resized = img.resize(ICON_SIZE, ICON_SIZE, FilterType::Lanczos3).to_rgba8();

    let mut canvas = RgbaImage::new(ICON_SIZE, ICON_SIZE);
    let offset_x = ((ICON_SIZE - resized.width()) / 2) as i64;
    let offset_y = ((ICON_SIZE - resized.height()) / 2) as i64;
    overlay(&mut canvas, &resized, offset_x, offset_y);

    let mut png_bytes = Vec::new();
    canvas
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("Failed to encode PNG icon: {e}"))?;

    let encoded = BASE64_STANDARD.encode(&png_bytes);
    Ok(format!("data:image/png;base64,{encoded}"))
}

pub fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    let response = ureq::get(url)
        .set("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15))
        .call()
        .map_err(|e| format!("HTTP request failed: {e}"))?;

    let mut buf = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed to read response body: {e}"))?;
    Ok(buf)
}

/// Resolve the launcher profile icon Data URI for an instance.
///
/// Returns `Ok((data_uri, warning_message))`. Missing or failed remote icons
/// yield `Ok((None, Some(warning)))` instead of aborting the import.
pub fn resolve_instance_icon(
    instance: &CurseForgeInstance,
    custom_icon: Option<&Path>,
    downloader: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(Option<String>, Option<String>), String> {
    if let Some(custom) = custom_icon {
        let expanded = crate::paths::expand_tilde(custom);
        if !expanded.is_file() {
            return Err(format!("Custom icon file not found: {}", expanded.display()));
        }
        let raw = fs::read(&expanded)
            .map_err(|e| format!("Failed to read custom icon {}: {e}", expanded.display()))?;
        return Ok((Some(image_bytes_to_data_uri(&raw)?), None));
    }

    if let Some(local_path) = instance.profile_image_path.as_deref() {
        if local_path.is_file() {
            return match fs::read(local_path)
                .map_err(|e| e.to_string())
                .and_then(|raw| image_bytes_to_data_uri(&raw))
            {
                Ok(uri) => Ok((Some(uri), None)),
                Err(err) => Ok((
                    None,
                    Some(format!(
                        "Could not read local profile icon ({}): {err}",
                        local_path.display()
                    )),
                )),
            };
        }
    }

    if let Some(url) = instance.thumbnail_url.as_deref() {
        return match downloader(url).and_then(|raw| image_bytes_to_data_uri(&raw)) {
            Ok(uri) => Ok((Some(uri), None)),
            Err(err) => Ok((None, Some(format!("Could not fetch modpack icon: {err}")))),
        };
    }

    Ok((None, None))
}
