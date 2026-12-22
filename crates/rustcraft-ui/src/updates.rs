//! Update checks against the project's GitHub Releases.
//!
//! The flow mirrors the Craft updater: fetch the latest release, keep only the
//! asset that matches this platform, and offer a download when the release is
//! newer than the running build. Installing hands the downloaded installer to
//! the operating system, which replaces RustCraft and restarts it.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Endpoint returning the latest published RustCraft release.
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/scorpionlegend/RustCraft/releases/latest";

/// One downloadable file attached to a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
}

/// A published release, with the assets needed to update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatestRelease {
    /// Version without the leading `v`, e.g. `1.0.0`.
    pub version: String,
    /// Release page the user can browse.
    pub url: String,
    /// Short excerpt of the release notes.
    pub notes: String,
    /// Installers attached to the release.
    pub assets: Vec<ReleaseAsset>,
}

/// Version of the running build.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Whether `candidate` is a newer dotted version than `current`.
///
/// Pre-release and build suffixes are ignored; missing components count as 0.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    fn parse(text: &str) -> Vec<u64> {
        text.trim()
            .trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    }

    let current = parse(current);
    let candidate = parse(candidate);
    for index in 0..current.len().max(candidate.len()) {
        let old = current.get(index).copied().unwrap_or(0);
        let new = candidate.get(index).copied().unwrap_or(0);
        if old != new {
            return new > old;
        }
    }
    false
}

/// The installer to prefer on `os`, best first.
fn preferred_suffixes(os: &str) -> &'static [&'static str] {
    match os {
        "windows" => &["x64-setup.exe", "x64_en-US.msi", ".msi"],
        "macos" => &[".dmg", ".pkg", "app.zip"],
        _ => &[".AppImage", "_amd64.deb", ".rpm", ".tar.gz"],
    }
}

/// Pick the installer asset that fits the current platform.
pub fn pick_asset<'a>(release: &'a LatestRelease, os: &str) -> Option<&'a ReleaseAsset> {
    preferred_suffixes(os)
        .iter()
        .find_map(|suffix| release.assets.iter().find(|asset| asset.name.ends_with(suffix)))
}

/// Parse a GitHub release response into [`LatestRelease`].
pub fn parse_release(body: &Value) -> Option<LatestRelease> {
    let tag = body.get("tag_name")?.as_str()?;
    let version = tag.trim().trim_start_matches('v').to_string();
    let url = body
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("https://github.com/scorpionlegend/RustCraft/releases")
        .to_string();
    let notes = body
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .lines()
        .take(8)
        .collect::<Vec<_>>()
        .join("\n");
    let assets = body
        .get("assets")
        .and_then(Value::as_array)
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    Some(ReleaseAsset {
                        name: asset.get("name")?.as_str()?.to_string(),
                        url: asset.get("browser_download_url")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(LatestRelease {
        version,
        url,
        notes,
        assets,
    })
}

/// Fetch the latest release from GitHub.
pub async fn fetch_latest(client: &reqwest::Client) -> Result<LatestRelease, String> {
    let response = client
        .get(LATEST_RELEASE_API)
        .header("User-Agent", format!("RustCraft/{}", current_version()))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("GitHub returned {}", response.status()));
    }
    let body: Value = response.json().await.map_err(|err| err.to_string())?;
    parse_release(&body).ok_or_else(|| "unexpected release response".to_string())
}

/// Download `asset` into `directory` and return the saved path.
pub async fn download_asset(
    client: &reqwest::Client,
    asset: &ReleaseAsset,
    directory: &Path,
) -> Result<PathBuf, String> {
    let response = client
        .get(&asset.url)
        .header("User-Agent", format!("RustCraft/{}", current_version()))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("download returned {}", response.status()));
    }
    let bytes = response.bytes().await.map_err(|err| err.to_string())?;
    std::fs::create_dir_all(directory).map_err(|err| err.to_string())?;
    let path = directory.join(&asset.name);
    std::fs::write(&path, &bytes).map_err(|err| err.to_string())?;
    Ok(path)
}

/// Hand a downloaded installer to the operating system.
pub fn launch_installer(path: &Path) -> Result<(), String> {
    use std::process::Command;

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let result = if cfg!(windows) {
        if name.ends_with(".msi") {
            Command::new("msiexec").arg("/i").arg(path).spawn()
        } else {
            Command::new(path).spawn()
        }
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(path).spawn()
    } else {
        Command::new("xdg-open").arg(path).spawn()
    };
    result
        .map(|_| ())
        .map_err(|err| format!("cannot start the installer: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(names: &[&str]) -> LatestRelease {
        LatestRelease {
            version: "1.0.0".into(),
            url: "https://example.invalid".into(),
            notes: String::new(),
            assets: names
                .iter()
                .map(|name| ReleaseAsset {
                    name: (*name).into(),
                    url: format!("https://example.invalid/{name}"),
                })
                .collect(),
        }
    }

    #[test]
    fn compares_dotted_versions() {
        assert!(is_newer("0.1.0", "v1.0.0"));
        assert!(is_newer("1.0.0", "1.0.1"));
        assert!(is_newer("1.0", "1.0.1"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("2.0.0", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0-beta.1"));
        assert!(is_newer("1.0.0", "1.1.0-rc.1"));
    }

    #[test]
    fn picks_the_installer_for_each_platform() {
        let all = release(&[
            "RustCraft_1.0.0_x64-setup.exe",
            "RustCraft_1.0.0_x64_en-US.msi",
            "RustCraft_1.0.0_aarch64.dmg",
            "RustCraft_1.0.0_aarch64.pkg",
            "RustCraft_1.0.0_amd64.AppImage",
            "rustcraft_1.0.0_amd64.deb",
        ]);
        assert_eq!(pick_asset(&all, "windows").unwrap().name, "RustCraft_1.0.0_x64-setup.exe");
        assert_eq!(pick_asset(&all, "macos").unwrap().name, "RustCraft_1.0.0_aarch64.dmg");
        assert_eq!(pick_asset(&all, "linux").unwrap().name, "RustCraft_1.0.0_amd64.AppImage");

        let deb_only = release(&["rustcraft_1.0.0_amd64.deb"]);
        assert_eq!(pick_asset(&deb_only, "linux").unwrap().name, "rustcraft_1.0.0_amd64.deb");
        assert!(pick_asset(&release(&[]), "windows").is_none());
    }

    #[test]
    fn parses_a_release_response() {
        let release = parse_release(&json!({
            "tag_name": "v1.2.3",
            "html_url": "https://github.com/scorpionlegend/RustCraft/releases/tag/v1.2.3",
            "body": "Line one\nLine two",
            "assets": [
                { "name": "RustCraft_1.2.3_x64-setup.exe", "browser_download_url": "https://example.invalid/setup.exe" }
            ]
        }))
        .expect("release");
        assert_eq!(release.version, "1.2.3");
        assert_eq!(
            release.url,
            "https://github.com/scorpionlegend/RustCraft/releases/tag/v1.2.3"
        );
        assert_eq!(release.notes, "Line one\nLine two");
        assert_eq!(release.assets.len(), 1);
        assert_eq!(release.assets[0].name, "RustCraft_1.2.3_x64-setup.exe");
    }

    #[test]
    fn rejects_a_response_without_a_tag() {
        assert_eq!(parse_release(&json!({ "body": "notes" })), None);
    }
}
