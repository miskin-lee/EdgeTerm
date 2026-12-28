//! Update checks against GitHub Releases (`src/updater.ts`).

use std::cmp::Ordering;

pub const RELEASES_URL: &str = "https://github.com/o-i-i-o/EdgeTerm/releases/latest";
const LATEST_API: &str = "https://api.github.com/repos/o-i-i-o/EdgeTerm/releases/latest";

/// Builds a command for the external tools the updater runs. The release
/// binary is a GUI app with no console on Windows, so a console helper such as
/// `curl` would otherwise get a fresh console window that flashes while it
/// runs; `CREATE_NO_WINDOW` suppresses it.
#[cfg(target_os = "windows")]
fn helper_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(target_os = "windows"))]
fn helper_command(program: &str) -> std::process::Command {
    std::process::Command::new(program)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub url: String,
    pub body: String,
    /// Direct download for this platform, when the release ships one.
    pub download: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        current: String,
    },
    Available {
        current: String,
        release: ReleaseInfo,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Installing {
        version: String,
    },
    Error {
        message: String,
    },
}

fn normalize_version(version: &str) -> &str {
    let version = version.trim();
    version
        .strip_prefix('v')
        .or_else(|| version.strip_prefix('V'))
        .unwrap_or(version)
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let numeric_order = |left: &str, right: &str| {
        let left = left.trim_start_matches('0');
        let right = right.trim_start_matches('0');
        left.len().cmp(&right.len()).then_with(|| left.cmp(right))
    };
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(left), Some(right)) => {
                let order = match (numeric(left), numeric(right)) {
                    (true, true) => numeric_order(left, right),
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => left.cmp(right),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Compares two version strings segment by segment; numeric parts compare as
/// numbers, a prerelease sorts before its release, and a missing segment is
/// zero. Build metadata (`+...`) is ignored for precedence.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parse(version: &str) -> (Vec<u64>, Option<&str>) {
        let version = normalize_version(version);
        let version = version.split('+').next().unwrap_or(version);
        let (core, pre) = match version.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (version, None),
        };
        let numbers = core
            .split('.')
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect();
        (numbers, pre)
    }
    let (a_numbers, a_pre) = parse(a);
    let (b_numbers, b_pre) = parse(b);
    let len = a_numbers.len().max(b_numbers.len());
    for index in 0..len {
        let left = a_numbers.get(index).copied().unwrap_or(0);
        let right = b_numbers.get(index).copied().unwrap_or(0);
        match left.cmp(&right) {
            Ordering::Equal => {}
            order => return order,
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => compare_prerelease(left, right),
    }
}

pub fn parse_release(json: &str) -> Option<ReleaseInfo> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let version = normalize_version(value.get("tag_name")?.as_str()?).to_string();
    if version.is_empty() {
        return None;
    }
    let url = value
        .get("html_url")
        .and_then(|field| field.as_str())
        .unwrap_or(RELEASES_URL)
        .to_string();
    let body = value
        .get("body")
        .and_then(|field| field.as_str())
        .unwrap_or("")
        .to_string();
    let download = pick_asset(&value);
    Some(ReleaseInfo {
        version,
        url,
        body,
        download,
    })
}

/// Chooses the release asset that fits this platform, preferring a plain
/// executable over installers and archives.
fn pick_asset(release: &serde_json::Value) -> Option<String> {
    let assets = release.get("assets")?.as_array()?;
    let mut candidates: Vec<(String, String)> = Vec::new();
    for asset in assets {
        let Some(name) = asset.get("name").and_then(|field| field.as_str()) else {
            continue;
        };
        let Some(url) = asset
            .get("browser_download_url")
            .and_then(|field| field.as_str())
        else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".sig") || lower.ends_with(".sha256") {
            continue;
        }
        candidates.push((lower, url.to_string()));
    }
    let os = std::env::consts::OS;
    let keywords: &[&str] = match os {
        "macos" => &["macos", "darwin", "osx", "apple"],
        "windows" => &["windows", "win64", "win32", "setup", "msi"],
        _ => &["linux", "x86_64", "amd64"],
    };
    let mut choices: Vec<(u8, String)> = Vec::new();
    for (name, url) in &candidates {
        if !keywords.iter().any(|keyword| name.contains(keyword)) {
            continue;
        }
        let rank = if !name.contains('.') || name.ends_with(".exe") {
            0
        } else if name.ends_with(".appimage") {
            1
        } else if name.ends_with(".deb") || name.ends_with(".rpm") || name.ends_with(".msi") {
            2
        } else {
            3
        };
        choices.push((rank, url.clone()));
    }
    choices.sort_by_key(|(rank, _)| *rank);
    choices.into_iter().next().map(|(_, url)| url)
}

/// Downloads `url` to a temporary file, reporting progress as it grows.
pub fn download(
    lang: &str,
    url: &str,
    on_progress: &dyn Fn(u64, Option<u64>),
) -> Result<std::path::PathBuf, String> {
    let name = url.rsplit('/').next().unwrap_or("edgeterm-update");
    let dir = std::env::temp_dir().join("EdgeTerm").join("updates");
    std::fs::create_dir_all(&dir).map_err(|error| {
        crate::i18n::translate(
            lang,
            "Cannot create {dir}: {error}",
            &[("dir", &format!("{dir:?}")), ("error", &error.to_string())],
        )
    })?;
    let target = dir.join(name);
    let total = content_length(url);
    let mut child = helper_command("curl")
        .args(["-fsSL", "--max-time", "600", "-o"])
        .arg(&target)
        .arg(url)
        .spawn()
        .map_err(|error| {
            crate::i18n::translate(
                lang,
                "Cannot start the download: {error}",
                &[("error", &error.to_string())],
            )
        })?;
    loop {
        let downloaded = std::fs::metadata(&target)
            .map(|meta| meta.len())
            .unwrap_or(0);
        on_progress(downloaded, total);
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => {
                let _ = std::fs::remove_file(&target);
                return Err(crate::i18n::translate(
                    lang,
                    "Download failed (curl exited with {status})",
                    &[("status", &status.to_string())],
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(120)),
            Err(error) => {
                return Err(crate::i18n::translate(
                    lang,
                    "Download failed: {error}",
                    &[("error", &error.to_string())],
                ));
            }
        }
    }
    let downloaded = std::fs::metadata(&target)
        .map(|meta| meta.len())
        .unwrap_or(0);
    on_progress(downloaded, Some(downloaded));
    Ok(target)
}

fn content_length(url: &str) -> Option<u64> {
    let output = helper_command("curl")
        .args(["-fsSLI", "--max-time", "20", url])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| {
            line.strip_prefix("content-length:")
                .or_else(|| line.strip_prefix("Content-Length:"))
        })
        .filter_map(|value| value.trim().parse::<u64>().ok())
        .next_back()
}

/// What happened to a finished download.
pub enum InstallOutcome {
    /// The running binary was replaced and the app should restart.
    Replaced,
    /// A package or archive: left on disk for the person to install.
    Downloaded(std::path::PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateFormat {
    RawExecutable,
    AppImage,
    Deb,
    Msi,
    Other,
}

/// Picks the installation path from the asset name and its first bytes, so an
/// AppImage is never mistaken for the plain ELF binary it is wrapped around.
fn classify_update(name: &str, head: &[u8]) -> UpdateFormat {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".appimage") {
        return UpdateFormat::AppImage;
    }
    if lower.ends_with(".deb") {
        return UpdateFormat::Deb;
    }
    if lower.ends_with(".msi") {
        return UpdateFormat::Msi;
    }
    let appimage = head.len() >= 11 && (&head[8..11] == b"AI\x01" || &head[8..11] == b"AI\x02");
    if appimage {
        return UpdateFormat::AppImage;
    }
    let elf = head.starts_with(b"\x7fELF");
    let pe = head.len() >= 2 && head[0] == b'M' && head[1] == b'Z';
    if elf || pe {
        UpdateFormat::RawExecutable
    } else {
        UpdateFormat::Other
    }
}

fn update_format(path: &std::path::Path) -> UpdateFormat {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut head = [0u8; 16];
    let read = std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read(&mut file, &mut head))
        .unwrap_or(0);
    classify_update(name, &head[..read])
}

/// Installs a downloaded update according to its package format: plain
/// executables and AppImages replace the running copy, `.deb` and `.msi`
/// packages are handed to the platform installer, and anything else stays on
/// disk for the person to install.
pub fn install(lang: &str, path: &std::path::Path) -> Result<InstallOutcome, String> {
    match update_format(path) {
        UpdateFormat::RawExecutable => replace_running_binary(lang, path),
        #[cfg(target_os = "linux")]
        UpdateFormat::AppImage => install_appimage(lang, path),
        #[cfg(not(target_os = "linux"))]
        UpdateFormat::AppImage => Ok(InstallOutcome::Downloaded(path.to_path_buf())),
        #[cfg(target_os = "linux")]
        UpdateFormat::Deb => install_deb(path),
        #[cfg(not(target_os = "linux"))]
        UpdateFormat::Deb => Ok(InstallOutcome::Downloaded(path.to_path_buf())),
        #[cfg(target_os = "windows")]
        UpdateFormat::Msi => install_msi(path),
        #[cfg(not(target_os = "windows"))]
        UpdateFormat::Msi => Ok(InstallOutcome::Downloaded(path.to_path_buf())),
        UpdateFormat::Other => Ok(InstallOutcome::Downloaded(path.to_path_buf())),
    }
}

fn replace_running_binary(lang: &str, path: &std::path::Path) -> Result<InstallOutcome, String> {
    let current = std::env::current_exe().map_err(|error| {
        crate::i18n::translate(
            lang,
            "Cannot find the running binary: {error}",
            &[("error", &error.to_string())],
        )
    })?;
    let staged = current.with_extension("new");
    copy_staged(lang, path, &staged)?;
    let backup = current.with_extension("old");
    let _ = std::fs::remove_file(&backup);
    std::fs::rename(&current, &backup).map_err(|error| {
        crate::i18n::translate(
            lang,
            "Cannot replace the running binary: {error}",
            &[("error", &error.to_string())],
        )
    })?;
    if let Err(error) = std::fs::rename(&staged, &current) {
        if let Err(restore) = std::fs::rename(&backup, &current) {
            return Err(crate::i18n::translate(
                lang,
                "Cannot replace the running binary: {error}; restoring the previous binary also failed: {restore}",
                &[
                    ("error", &error.to_string()),
                    ("restore", &restore.to_string()),
                ],
            ));
        }
        return Err(crate::i18n::translate(
            lang,
            "Cannot replace the running binary: {error}",
            &[("error", &error.to_string())],
        ));
    }
    Ok(InstallOutcome::Replaced)
}

fn copy_staged(
    lang: &str,
    source: &std::path::Path,
    staged: &std::path::Path,
) -> Result<(), String> {
    std::fs::copy(source, staged).map_err(|error| {
        crate::i18n::translate(
            lang,
            "Cannot stage the update: {error}",
            &[("error", &error.to_string())],
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755)).map_err(
            |error| {
                crate::i18n::translate(
                    lang,
                    "Cannot make the update executable: {error}",
                    &[("error", &error.to_string())],
                )
            },
        )?;
    }
    Ok(())
}

/// Replaces the AppImage this process was started from. Running unpacked (no
/// `APPIMAGE` path) leaves the download for the person to move into place.
#[cfg(target_os = "linux")]
fn install_appimage(lang: &str, path: &std::path::Path) -> Result<InstallOutcome, String> {
    let target = std::env::var_os("APPIMAGE")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::current_exe().ok().filter(|current| {
                current
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("AppImage"))
            })
        });
    let Some(target) = target else {
        return Ok(InstallOutcome::Downloaded(path.to_path_buf()));
    };
    let staged = target.with_file_name(format!(
        ".{}.new",
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "EdgeTerm.AppImage".into())
    ));
    if copy_staged(lang, path, &staged).is_err() {
        let _ = std::fs::remove_file(&staged);
        return Ok(InstallOutcome::Downloaded(path.to_path_buf()));
    }
    if std::fs::rename(&staged, &target).is_err() {
        let _ = std::fs::remove_file(&staged);
        return Ok(InstallOutcome::Downloaded(path.to_path_buf()));
    }
    Ok(InstallOutcome::Replaced)
}

/// Installs a `.deb` through the system package manager. A cancelled polkit
/// prompt or a dependency error leaves the file on disk for a manual install.
#[cfg(target_os = "linux")]
fn install_deb(path: &std::path::Path) -> Result<InstallOutcome, String> {
    let attempts: [(&str, &[&str]); 3] = [
        ("pkexec", &["dpkg", "-i"]),
        ("sudo", &["-n", "dpkg", "-i"]),
        ("dpkg", &["-i"]),
    ];
    for (program, prefix) in attempts {
        let mut command = std::process::Command::new(program);
        command.args(prefix).arg(path);
        match command.status() {
            Ok(status) if status.success() => return Ok(InstallOutcome::Replaced),
            Ok(_) => return Ok(InstallOutcome::Downloaded(path.to_path_buf())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Ok(InstallOutcome::Downloaded(path.to_path_buf())),
        }
    }
    Ok(InstallOutcome::Downloaded(path.to_path_buf()))
}

/// Runs the Windows Installer passively so the package replaces the running
/// copy and restarts EdgeTerm afterwards.
#[cfg(target_os = "windows")]
fn install_msi(path: &std::path::Path) -> Result<InstallOutcome, String> {
    match helper_command("msiexec")
        .arg("/i")
        .arg(path)
        .arg("/passive")
        .arg("/norestart")
        .status()
    {
        Ok(status) if status.success() || status.code() == Some(3010) => {
            Ok(InstallOutcome::Replaced)
        }
        _ => Ok(InstallOutcome::Downloaded(path.to_path_buf())),
    }
}

/// Starts the new binary and ends this process.
pub fn relaunch(lang: &str) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|error| {
        crate::i18n::translate(
            lang,
            "Cannot find the running binary: {error}",
            &[("error", &error.to_string())],
        )
    })?;
    #[cfg(target_os = "linux")]
    let executable = std::env::var_os("APPIMAGE")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|path| path.exists())
        .unwrap_or(current);
    #[cfg(not(target_os = "linux"))]
    let executable = current;
    std::process::Command::new(executable)
        .spawn()
        .map_err(|error| {
            crate::i18n::translate(
                lang,
                "Cannot restart EdgeTerm: {error}",
                &[("error", &error.to_string())],
            )
        })?;
    std::process::exit(0);
}

/// Blocking check, run on the background executor. Fetches the latest release
/// with the system `curl` so the build needs no HTTP client.
pub fn check_for_update(lang: &str, current: &str) -> UpdateState {
    let output = helper_command("curl")
        .args([
            "-fsSL",
            "--max-time",
            "20",
            "-H",
            "User-Agent: EdgeTerm",
            LATEST_API,
        ])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            match parse_release(&text) {
                Some(release) => {
                    if compare_versions(&release.version, current) == Ordering::Greater {
                        UpdateState::Available {
                            current: current.to_string(),
                            release,
                        }
                    } else {
                        UpdateState::UpToDate {
                            current: current.to_string(),
                        }
                    }
                }
                None => UpdateState::Error {
                    message: crate::i18n::t(lang, "Unexpected response from the release server")
                        .to_string(),
                },
            }
        }
        Ok(output) => UpdateState::Error {
            message: crate::i18n::translate(lang, "Update check failed (curl exited with {})", &[])
                .replacen("{}", &output.status.to_string(), 1),
        },
        Err(error) => UpdateState::Error {
            message: crate::i18n::translate(
                lang,
                "Update check failed: {error}",
                &[("error", &error.to_string())],
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_with_prereleases() {
        assert_eq!(compare_versions("1.0.8", "1.0.8"), Ordering::Equal);
        assert_eq!(compare_versions("v1.0.10", "1.0.8"), Ordering::Greater);
        assert_eq!(compare_versions("1.0.8-oi-io3", "1.0.8"), Ordering::Less);
        assert_eq!(compare_versions("2.0", "2.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.9.9", "1.10.0"), Ordering::Less);
        assert_eq!(
            compare_versions("1.0.0-alpha.10", "1.0.0-alpha.9"),
            Ordering::Greater
        );
        assert_eq!(compare_versions("1.0.0-1", "1.0.0-alpha"), Ordering::Less);
        assert_eq!(compare_versions("vv1.2.3", "1.2.3"), Ordering::Less);
        assert_eq!(compare_versions("v1.2.3+build.5", "1.2.3"), Ordering::Equal);
        assert_eq!(
            compare_versions("1.2.3-rc.1+sha", "1.2.3-rc.2"),
            Ordering::Less
        );
    }

    #[test]
    fn parses_github_release_json() {
        let release = parse_release(
            r#"{"tag_name":"v1.2.3","html_url":"https://example/release","body":"Notes","assets":[
                {"name":"edgeterm-linux-x86_64.AppImage","browser_download_url":"https://example/app-linux"},
                {"name":"edgeterm-windows-x86_64.exe","browser_download_url":"https://example/app-windows"},
                {"name":"edgeterm-macos","browser_download_url":"https://example/app-macos"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(release.version, "1.2.3");
        assert_eq!(release.url, "https://example/release");
        assert_eq!(release.body, "Notes");
        assert!(release.download.is_some());
        assert!(parse_release("{}").is_none());
        assert!(parse_release("not json").is_none());
    }

    #[test]
    fn classifies_update_packages_before_bare_executables() {
        let elf = b"\x7fELF\x02\x01\x01\x00";
        let appimage = b"\x7fELF\x02\x01\x01\x00AI\x02";
        assert_eq!(
            classify_update("edgeterm-linux-x86_64.AppImage", elf),
            UpdateFormat::AppImage
        );
        assert_eq!(
            classify_update("edgeterm-linux-x86_64", appimage),
            UpdateFormat::AppImage
        );
        assert_eq!(
            classify_update("edgeterm_1.2.3_amd64.deb", b"!<arch>\n"),
            UpdateFormat::Deb
        );
        assert_eq!(
            classify_update("edgeterm-windows-x64.msi", b"\xd0\xcf\x11\xe0"),
            UpdateFormat::Msi
        );
        assert_eq!(
            classify_update("edgeterm-linux-x86_64", elf),
            UpdateFormat::RawExecutable
        );
        assert_eq!(
            classify_update("edgeterm-windows-x64.exe", b"MZ\x90\x00"),
            UpdateFormat::RawExecutable
        );
        assert_eq!(
            classify_update("edgeterm.tar.gz", b"\x1f\x8b\x08\x00"),
            UpdateFormat::Other
        );
    }
}
