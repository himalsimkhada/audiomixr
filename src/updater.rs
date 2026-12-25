//! Installs new versions from GitHub releases, only when asked to. The new file is put in place
//! while the app runs and takes effect the next time it is opened.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

/// Every full release carries a `latest.json`, and this address always leads to
/// the newest one (pre-releases do not count). GitHub's API would do too, but it
/// allows only 60 checks an hour per internet address, which some providers
/// share between many homes.
const REPO: &str = "https://github.com/himalsimkhada/audiomixr";
const MAX_SIZE: u64 = 100 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    NotChecked,
    Working,
    UpToDate,
    /// Installed; runs the next time the app is opened.
    Ready(String),
    Failed(String),
}

pub type Shared = Arc<Mutex<Status>>;

/// The contents of `latest.json`, written by `build-windows.sh`.
#[derive(Deserialize)]
struct Latest {
    version: String,
    sha256: String,
}

/// Removes the version replaced by the last update. It was in use until now.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fs::remove_file(sibling(&exe, "old"));
    }
}

/// Looks for a new version once and installs it, on another thread.
pub fn check(status: Shared, notify: impl Fn() + Send + 'static) {
    // Builds under development must not replace themselves.
    if !cfg!(all(windows, not(debug_assertions))) {
        let message = "Updates only work in the released Windows app";
        *status.lock().unwrap() = Status::Failed(message.into());
        return;
    }
    *status.lock().unwrap() = Status::Working;
    thread::spawn(move || {
        let result = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|exe| update(env!("CARGO_PKG_VERSION"), &exe));
        *status.lock().unwrap() = match result {
            Ok(Some(version)) => Status::Ready(version),
            Ok(None) => Status::UpToDate,
            Err(e) => Status::Failed(e),
        };
        notify();
    });
}

/// Returns the version installed, or `None` when already up to date.
fn update(current: &str, exe: &Path) -> Result<Option<String>, String> {
    let agent = agent();
    let latest: Latest = download(
        &agent,
        &format!("{REPO}/releases/latest/download/latest.json"),
    )
    .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
    .map_err(|e| format!("Couldn't check for updates: {e}"))?;
    let version = latest.version;
    if !is_newer(&version, current)? {
        return Ok(None);
    }
    let bytes = download(
        &agent,
        &format!("{REPO}/releases/download/v{version}/audiomixr.exe"),
    )
    .map_err(|e| format!("Couldn't download version {version}: {e}"))?;
    if !matches_checksum(&bytes, &latest.sha256) {
        return Err(format!(
            "Version {version} was not installed: the download is damaged"
        ));
    }
    install(&bytes, exe).map_err(|e| format!("Couldn't install version {version}: {e}"))?;
    Ok(Some(version))
}

fn download(agent: &Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let body = response.body_mut().with_config().limit(MAX_SIZE);
    body.read_to_vec().map_err(|e| e.to_string())
}

/// Uses the TLS built into Windows, so there are no certificates to ship.
fn agent() -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .https_only(true)
        .user_agent("AudioMixr")
        .timeout_global(Some(Duration::from_secs(120)))
        .tls_config(tls)
        .build()
        .into()
}

/// Only plain "1.2.3" versions. This also keeps odd text out of the download address.
fn parse(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut next = || parts.next()?.parse().ok();
    let parsed = [next()?, next()?, next()?];
    parts.next().is_none().then_some(parsed)
}

fn is_newer(version: &str, current: &str) -> Result<bool, String> {
    let parsed = parse(version).ok_or("Couldn't read the latest version number")?;
    Ok(Some(parsed) > parse(current))
}

fn matches_checksum(bytes: &[u8], expected: &str) -> bool {
    let actual: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    actual.eq_ignore_ascii_case(expected)
}

fn sibling(exe: &Path, extension: &str) -> PathBuf {
    exe.with_extension(format!("{extension}.exe"))
}

/// Windows will not overwrite a running exe, but it does allow renaming one.
fn install(bytes: &[u8], exe: &Path) -> io::Result<()> {
    let (new, old) = (sibling(exe, "new"), sibling(exe, "old"));
    fs::write(&new, bytes)?;
    if let Err(e) = fs::rename(exe, &old) {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = fs::rename(&new, exe) {
        // Put the working version back.
        fs::rename(&old, exe)?;
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("audiomixr-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn compares_versions_as_numbers() {
        assert_eq!(is_newer("0.10.0", "0.9.0"), Ok(true));
        assert_eq!(is_newer("0.9.0", "0.9.0"), Ok(false));
        assert_eq!(is_newer("0.9.0", "1.0.0"), Ok(false));
        for bad in ["", "1.0", "1.0.0-beta", "1.0.0.0", "../1.0.0"] {
            assert!(is_newer(bad, "0.1.0").is_err(), "{bad}");
        }
    }

    #[test]
    fn damaged_downloads_are_noticed() {
        let abc = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert!(matches_checksum(b"abc", abc));
        assert!(!matches_checksum(b"abd", abc));
        assert!(!matches_checksum(b"abc", ""));
    }

    #[test]
    fn install_swaps_the_file_and_keeps_the_old_one() {
        let dir = temp("install");
        let exe = dir.join("audiomixr.exe");
        fs::write(&exe, "old").unwrap();
        install(b"new", &exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(dir.join("audiomixr.old.exe")).unwrap(), b"old");
        assert!(!dir.join("audiomixr.new.exe").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Run the two below with `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs the internet"]
    fn downloads_a_release_from_github() {
        let url = format!("{REPO}/releases/download/v0.2.0/audiomixr.exe");
        let bytes = download(&agent(), &url).unwrap();
        let sha256 = "32d04d111d2e469cd5733ae98693e1cf99f966812fa23b9743c3a33b06c13650";
        assert!(matches_checksum(&bytes, sha256));
        assert!(download(&agent(), &format!("{REPO}/no-such-page")).is_err());
    }

    #[test]
    #[ignore = "needs the internet"]
    fn updates_to_the_latest_release() {
        let dir = temp("github");
        let exe = dir.join("audiomixr.exe");
        fs::write(&exe, "old").unwrap();
        update("0.1.0", &exe).unwrap().expect("a newer version");
        assert!(
            fs::read(&exe).unwrap().starts_with(b"MZ"),
            "a Windows program"
        );
        assert_eq!(update("999.0.0", &exe), Ok(None));
        fs::remove_dir_all(dir).unwrap();
    }
}
