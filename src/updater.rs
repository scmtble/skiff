use anyhow::{Context, Result, anyhow, bail};
use async_channel::Sender;
use ring::digest::{Context as DigestContext, SHA256};
use semver::Version;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const CURRENT_VERSION: &str = match option_env!("SKIFF_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};
pub const DEFAULT_UPDATE_FEED_URL: &str =
    "https://github.com/skiffio/skiff/releases/latest/download/latest.json";
pub const RELEASES_PAGE_URL: &str = "https://github.com/skiffio/skiff/releases/latest";

#[derive(Debug, Clone, Deserialize)]
pub struct LatestManifest {
    pub version: String,
    #[serde(default)]
    pub pub_date: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub platforms: HashMap<String, PlatformAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlatformAsset {
    pub url: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub pub_date: Option<String>,
    pub notes: String,
    pub asset: Option<PlatformAsset>,
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading {
        info: UpdateInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    Installing(UpdateInfo),
    Error(String),
}

#[derive(Debug, Clone)]
pub enum UpdateProgress {
    Downloading { downloaded: u64, total: Option<u64> },
    Installing,
    Done,
    Failed(String),
}

/// Returns candidate platform keys for `latest.json` lookup, ordered by preference.
pub fn current_platform_keys() -> &'static [&'static str] {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["darwin-aarch64", "macos-aarch64", "darwin-arm64"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["darwin-x86_64", "macos-x86_64", "darwin-amd64"]
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        &["windows-x86_64", "windows-amd64", "win32-x86_64"]
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        &["windows-aarch64", "windows-arm64"]
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        &["linux-x86_64", "linux-amd64"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["linux-aarch64", "linux-arm64"]
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        &[]
    }
}

pub fn parse_version(raw: &str) -> Result<Version> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    Version::parse(trimmed).with_context(|| format!("Invalid semver version '{raw}'"))
}

pub fn is_newer_version(remote: &str, current: &str) -> Result<bool> {
    Ok(parse_version(remote)? > parse_version(current)?)
}

pub fn resolve_feed_url(custom: Option<&str>) -> String {
    custom
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| DEFAULT_UPDATE_FEED_URL.to_string())
}

/// Cleans up leftover `<exe>.old` binary from a previous Windows in-place update.
pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_backup_path(&exe);
        if old.exists() {
            let _ = fs::remove_file(&old);
        }
    }
}

fn old_backup_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("skiff/{CURRENT_VERSION}"))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .context("Failed to create HTTP client")
}

pub async fn check_for_update(feed_url: &str) -> Result<Option<UpdateInfo>> {
    let client = build_http_client(20)?;
    let resp = client
        .get(feed_url)
        .header("Accept", "application/json")
        .send()
        .await
        .with_context(|| format!("Failed to fetch update manifest from {feed_url}"))?;

    if !resp.status().is_success() {
        bail!("Update check returned HTTP {}", resp.status());
    }

    let body = resp.text().await.context("Failed to read latest.json body")?;
    parse_manifest_for_current_platform(&body, CURRENT_VERSION)
}

pub fn parse_manifest_for_current_platform(
    json_body: &str,
    current_version: &str,
) -> Result<Option<UpdateInfo>> {
    let manifest: LatestManifest =
        serde_json::from_str(json_body).context("Failed to parse latest.json")?;
    if !is_newer_version(&manifest.version, current_version)? {
        return Ok(None);
    }
    let asset = current_platform_keys()
        .iter()
        .find_map(|k| manifest.platforms.get(*k).cloned());

    let clean_ver = manifest.version.trim().trim_start_matches(['v', 'V']).to_string();
    Ok(Some(UpdateInfo {
        version: clean_ver,
        pub_date: manifest.pub_date,
        notes: manifest.notes.unwrap_or_default(),
        asset,
    }))
}

pub async fn download_and_install(
    info: UpdateInfo,
    progress_tx: Sender<UpdateProgress>,
) -> Result<()> {
    let asset = info
        .asset
        .as_ref()
        .ok_or_else(|| anyhow!("No release package found for this platform"))?;

    let client = build_http_client(600)?;
    let mut resp = client
        .get(&asset.url)
        .send()
        .await
        .with_context(|| format!("Failed to download {}", asset.url))?;

    if !resp.status().is_success() {
        bail!("Download failed with HTTP {}", resp.status());
    }

    let total = resp.content_length();
    let work_dir = std::env::temp_dir().join(format!(
        "skiff-update-{}-{}",
        info.version,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).context("Failed to create temp update directory")?;

    let filename = asset
        .url
        .split('?')
        .next()
        .and_then(|u| u.rsplit('/').next())
        .filter(|s| !s.is_empty())
        .unwrap_or("skiff-update.bin");
    let archive_path = work_dir.join(filename);

    let mut file = fs::File::create(&archive_path)
        .with_context(|| format!("Failed to create {}", archive_path.display()))?;
    let mut hasher = DigestContext::new(&SHA256);
    let mut downloaded: u64 = 0;

    let _ = progress_tx.try_send(UpdateProgress::Downloading { downloaded: 0, total });

    while let Some(chunk) = resp.chunk().await.context("Download stream error")? {
        file.write_all(&chunk).context("Failed to write update file")?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        let _ = progress_tx.try_send(UpdateProgress::Downloading { downloaded, total });
    }
    file.flush()?;
    drop(file);

    if let Some(expected) = asset
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let actual = hex_encode(hasher.finish().as_ref());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_dir_all(&work_dir);
            bail!(
                "SHA-256 verification failed (expected {}, got {})",
                expected,
                actual
            );
        }
    }

    let _ = progress_tx.send(UpdateProgress::Installing).await;

    let res = install_from_downloaded(&archive_path, &work_dir);
    if res.is_err() {
        let _ = fs::remove_dir_all(&work_dir);
    }
    res
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn install_from_downloaded(archive_path: &Path, work_dir: &Path) -> Result<()> {
    let lower = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let extract_dir = work_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;

    if lower.ends_with(".zip") {
        extract_zip(archive_path, &extract_dir)?;
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        extract_tar_gz(archive_path, &extract_dir)?;
    } else {
        // Bare executable file
        return replace_binary_and_restart(archive_path);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(current_app) = detect_macos_app_bundle() {
            if let Some(new_app) = find_app_bundle(&extract_dir) {
                return replace_macos_app_and_restart(&current_app, &new_app);
            }
        }
    }

    let bin_name = if cfg!(target_os = "windows") {
        "skiff.exe"
    } else {
        "skiff"
    };
    let new_bin = find_file_named(&extract_dir, bin_name)
        .ok_or_else(|| anyhow!("Could not find '{bin_name}' inside downloaded archive"))?;
    replace_binary_and_restart(&new_bin)
}

fn extract_zip(archive_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file).context("Invalid zip archive")?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(rel) = entry.enclosed_name().map(PathBuf::from) else {
            continue;
        };
        let out_path = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = fs::File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out_file)?;
        }
    }
    Ok(())
}

fn extract_tar_gz(archive_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    archive.unpack(dest).context("Failed to unpack tar.gz archive")?;
    Ok(())
}

fn find_file_named(root: &Path, target_name: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case(target_name) {
                    return Some(path);
                }
            }
        } else if path.is_dir() {
            if let Some(found) = find_file_named(&path, target_name) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_macos_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Typical path: /Applications/Skiff.app/Contents/MacOS/skiff
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension()?.to_str()? == "app" {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.extension().and_then(|e| e.to_str()) == Some("app") {
                return Some(path);
            }
            if let Some(found) = find_app_bundle(&path) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn replace_macos_app_and_restart(current_app: &Path, new_app: &Path) -> Result<()> {
    let pid = std::process::id();
    let script = r#"
pid="$1"
cur="$2"
new_app="$3"
bak="${cur}.old"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i+1))
done
rm -rf "$bak"
if mv "$cur" "$bak"; then
  if mv "$new_app" "$cur"; then
    rm -rf "$bak"
    xattr -dr com.apple.quarantine "$cur" 2>/dev/null || true
    open -n "$cur"
  else
    mv "$bak" "$cur"
  fi
fi
"#;
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("skiff-updater")
        .arg(pid.to_string())
        .arg(current_app)
        .arg(new_app)
        .spawn()
        .context("Failed to launch macOS app updater helper")?;
    Ok(())
}

fn replace_binary_and_restart(new_bin: &Path) -> Result<()> {
    let current_exe = std::env::current_exe().context("Failed to locate current executable")?;
    let parent = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Current executable has no parent directory"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let staged = parent.join(format!(".skiff-update-{}.tmp", std::process::id()));
        fs::copy(new_bin, &staged)
            .with_context(|| format!("Failed to stage updated binary to {}", staged.display()))?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        fs::rename(&staged, &current_exe).with_context(|| {
            let _ = fs::remove_file(&staged);
            format!("Failed to replace {}", current_exe.display())
        })?;
        Command::new(&current_exe)
            .spawn()
            .context("Failed to relaunch updated Skiff")?;
        Ok(())
    }

    #[cfg(windows)]
    {
        let backup = old_backup_path(&current_exe);
        let staged = parent.join(format!("skiff-update-{}.exe.tmp", std::process::id()));
        fs::copy(new_bin, &staged)
            .with_context(|| format!("Failed to stage updated binary to {}", staged.display()))?;
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(&current_exe, &backup).with_context(|| {
            let _ = fs::remove_file(&staged);
            format!(
                "Failed to rename running executable {} (try moving Skiff to a writable folder)",
                current_exe.display()
            )
        })?;
        if let Err(e) = fs::rename(&staged, &current_exe) {
            let _ = fs::rename(&backup, &current_exe);
            let _ = fs::remove_file(&staged);
            return Err(e).with_context(|| {
                format!("Failed to install new binary to {}", current_exe.display())
            });
        }
        Command::new(&current_exe)
            .spawn()
            .context("Failed to relaunch updated Skiff")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version_comparison() {
        assert!(is_newer_version("0.2.0", "0.1.0").unwrap());
        assert!(is_newer_version("v1.0.0", "0.9.9").unwrap());
        assert!(!is_newer_version("0.1.0", "0.1.0").unwrap());
        assert!(!is_newer_version("0.0.9", "0.1.0").unwrap());
    }

    #[test]
    fn test_manifest_parsing() {
        let json = r#"{
            "version": "v0.2.0",
            "pub_date": "2026-12-22T15:00:00Z",
            "notes": "Bug fixes",
            "platforms": {
                "windows-x86_64": { "url": "https://example.com/win.zip", "sha256": "abc" },
                "darwin-aarch64": { "url": "https://example.com/mac.tar.gz", "sha256": "def" },
                "linux-x86_64": { "url": "https://example.com/linux.tar.gz", "sha256": "ghi" }
            }
        }"#;
        let info = parse_manifest_for_current_platform(json, "0.1.0")
            .unwrap()
            .expect("should detect newer version");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.notes, "Bug fixes");
        assert!(info.asset.is_some());

        let none = parse_manifest_for_current_platform(json, "0.2.0").unwrap();
        assert!(none.is_none());
    }
}
