//! Updates for installed copies (Windows).
//!
//! A background thread looks for a newer release a few seconds after the start and every
//! few hours after that: it reads the signed manifest of the latest release (see
//! update_format.rs) from the public releases repository, and when it names a newer
//! version, downloads the setup program to `%LOCALAPPDATA%\Recvrve\updates` and checks it
//! against the manifest. A verified setup runs when the app ends (or right away with
//! Restart now): silently, it replaces the installed copy and, after Restart now, starts
//! the new one. The setup waits for this copy to have ended (see [`hold_running_mutex`]).
//!
//! The settings choose Automatic (download in the background, install on exit), Ask (show
//! that an update exists; download when asked) or Off. Copies that aren't installed (a
//! development build, Linux) and builds without the update key don't look for updates.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::update_format::{self, Manifest};

/// This copy's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Where releases are published: setups and their manifests.
pub const RELEASES_PAGE: &str = "https://github.com/odparovacc/recvrve-releases/releases";
const MANIFEST_URL: &str =
    "https://github.com/odparovacc/recvrve-releases/releases/latest/download/latest.json";
const DOWNLOAD_PREFIX: &str = "https://github.com/odparovacc/recvrve-releases/releases/download/";
/// The release key's public half (see tools in src/bin/recvrve-release.rs); empty in
/// builds without one, which then don't look for updates.
const PUBLIC_KEY: &str = include_str!("../installer/update-public-key.txt");
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// The name the running app holds and the setup waits on (installer/recvrve.iss).
#[cfg(windows)]
const RUNNING_MUTEX: &str = "RecvrveRunning";

/// What the settings choose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Download new versions in the background; install them when the app ends.
    #[default]
    Automatic,
    /// Show that a new version exists; download it when asked.
    Ask,
    /// Don't look (Check now still does).
    Off,
}

impl Mode {
    fn to_u8(self) -> u8 {
        match self {
            Mode::Automatic => 0,
            Mode::Ask => 1,
            Mode::Off => 2,
        }
    }

    fn from_u8(n: u8) -> Mode {
        match n {
            1 => Mode::Ask,
            2 => Mode::Off,
            _ => Mode::Automatic,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not looked yet.
    Idle,
    Checking,
    UpToDate,
    /// A newer version, not downloaded (Ask).
    Available(Manifest),
    Downloading {
        manifest: Manifest,
        done: u64,
    },
    /// Downloaded and verified: installs when the app ends.
    Ready {
        manifest: Manifest,
        path: PathBuf,
    },
    Failed(String),
}

impl Status {
    /// The newer version this is about, if any.
    pub fn manifest(&self) -> Option<&Manifest> {
        match self {
            Status::Available(m) => Some(m),
            Status::Downloading { manifest, .. } | Status::Ready { manifest, .. } => Some(manifest),
            _ => None,
        }
    }
}

enum Command {
    Check,
    Download,
    /// The mode changed.
    Wake,
}

/// Where updates come from and how they are checked.
struct Source {
    manifest_url: String,
    /// A setup's address must start with this.
    download_prefix: String,
    public_key: String,
    https_only: bool,
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
/// Counts changes of [`STATUS`], for the windows to notice them.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static MODE: AtomicU8 = AtomicU8::new(0);
/// Restart now: the setup starts the new version when done.
static RELAUNCH: AtomicBool = AtomicBool::new(false);
static COMMANDS: OnceLock<Mutex<Sender<Command>>> = OnceLock::new();
/// The newest manifest seen, for [`required_for_versus`].
static LATEST: Mutex<Option<Manifest>> = Mutex::new(None);

fn source() -> Option<&'static Source> {
    static SOURCE: OnceLock<Option<Source>> = OnceLock::new();
    SOURCE
        .get_or_init(|| {
            // Development builds can be pointed at a test server (see the README).
            #[cfg(debug_assertions)]
            if let Ok(url) = std::env::var("RECVRVE_UPDATE_MANIFEST") {
                return Some(Source {
                    manifest_url: url,
                    download_prefix: String::new(),
                    public_key: std::env::var("RECVRVE_UPDATE_KEY").unwrap_or_default(),
                    https_only: false,
                });
            }
            if !cfg!(windows) || !crate::configio::is_installed() || PUBLIC_KEY.trim().is_empty() {
                return None;
            }
            Some(Source {
                manifest_url: MANIFEST_URL.into(),
                download_prefix: DOWNLOAD_PREFIX.into(),
                public_key: PUBLIC_KEY.trim().into(),
                https_only: true,
            })
        })
        .as_ref()
}

/// Whether this copy looks for updates at all.
pub fn enabled() -> bool {
    source().is_some()
}

/// Starts looking for updates, if this copy does (see [`enabled`]).
pub fn start(mode: Mode) {
    let Some(source) = source() else {
        return;
    };
    MODE.store(mode.to_u8(), Ordering::Relaxed);
    let (tx, rx) = channel();
    if COMMANDS.set(Mutex::new(tx)).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("updates".into())
        .spawn(move || {
            clean_downloads();
            run(source, rx);
        });
}

pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or(Status::Idle)
}

/// Changes whenever [`status`] does.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn set_status(status: Status) {
    if let Ok(mut s) = STATUS.lock() {
        *s = status;
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn send(command: Command) {
    if let Some(tx) = COMMANDS.get()
        && let Ok(tx) = tx.lock()
    {
        let _ = tx.send(command);
    }
}

/// The settings changed.
pub fn set_mode(mode: Mode) {
    if MODE.swap(mode.to_u8(), Ordering::Relaxed) != mode.to_u8() {
        send(Command::Wake);
    }
}

fn mode() -> Mode {
    Mode::from_u8(MODE.load(Ordering::Relaxed))
}

/// Looks now, whatever the mode.
pub fn check_now() {
    send(Command::Check);
}

/// Downloads the version found (Ask).
pub fn download_now() {
    send(Command::Download);
}

/// Restart now: the setup will start the new version. The windows then close as usual.
pub fn restart_now() {
    RELAUNCH.store(true, Ordering::Relaxed);
}

/// The version versus needs, when the newest release says this copy is too old for it.
pub fn required_for_versus() -> Option<String> {
    let latest = LATEST.lock().ok()?.clone()?;
    let min = latest.min_version?;
    update_format::is_newer(&min, CURRENT).then_some(min)
}

fn run(source: &Source, commands: Receiver<Command>) {
    let mut next = Instant::now() + FIRST_CHECK_AFTER;
    let mut last: Option<Instant> = None;
    loop {
        let command = match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match command {
            Some(Command::Download) => {
                if let Status::Available(m) = status() {
                    download(source, m);
                }
                continue;
            }
            Some(Command::Check) => {}
            // Turned on again: look if it's been a while.
            Some(Command::Wake) => {
                let due = last.is_none_or(|t| t.elapsed() >= CHECK_EVERY);
                if mode() == Mode::Off || !due {
                    if mode() == Mode::Automatic
                        && let Status::Available(m) = status()
                    {
                        download(source, m);
                    }
                    continue;
                }
            }
            None => {
                if mode() == Mode::Off {
                    next = Instant::now() + CHECK_EVERY;
                    continue;
                }
            }
        }
        last = Some(Instant::now());
        next = Instant::now() + CHECK_EVERY;
        check(source);
        if mode() == Mode::Automatic
            && let Status::Available(m) = status()
        {
            download(source, m);
        }
    }
}

fn agent(source: &Source, timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(source.https_only)
        .timeout_global(Some(timeout))
        // GitHub sends downloads on to its file servers.
        .max_redirects(10)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn check(source: &Source) {
    let before = status();
    if !matches!(before, Status::Ready { .. }) {
        set_status(Status::Checking);
    }
    let manifest = match fetch_manifest(source) {
        Ok(m) => m,
        Err(e) => {
            // A failed look doesn't undo a download that is ready.
            if !matches!(before, Status::Ready { .. }) {
                set_status(Status::Failed(e));
            }
            return;
        }
    };
    if let Ok(mut latest) = LATEST.lock() {
        *latest = Some(manifest.clone());
    }
    if !update_format::is_newer(&manifest.version, CURRENT) {
        set_status(Status::UpToDate);
        return;
    }
    if let Status::Ready { manifest: m, .. } = &before
        && m == &manifest
    {
        set_status(before);
        return;
    }
    // Downloaded in an earlier session.
    if let Some(path) = download_path(&manifest)
        && matches_manifest(&path, &manifest).is_ok()
    {
        set_status(Status::Ready { manifest, path });
        return;
    }
    set_status(Status::Available(manifest));
}

fn fetch_manifest(source: &Source) -> Result<Manifest, String> {
    let response = agent(source, MANIFEST_TIMEOUT)
        .get(&source.manifest_url)
        .call()
        .map_err(|e| format!("Could not look for updates: {e}"))?;
    let bytes = response
        .into_body()
        .with_config()
        .limit(64 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Could not look for updates: {e}"))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("The update information is unreadable: {e}"))?;
    update_format::verify(&manifest, &source.public_key)?;
    if !manifest.url.starts_with(&source.download_prefix) {
        return Err("The update is not from the releases page: not installing it.".into());
    }
    Ok(manifest)
}

fn updates_dir() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("Recvrve").join("updates"))
}

fn download_path(m: &Manifest) -> Option<PathBuf> {
    Some(updates_dir()?.join(format!("Recvrve-{}-setup.exe", m.version)))
}

/// Whether the file at `path` is the setup `m` describes.
fn matches_manifest(path: &Path, m: &Manifest) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buf[..n]);
    }
    if size != m.size {
        return Err("The download has the wrong size.".into());
    }
    if update_format::hex(hash.finish().as_ref()) != m.sha256 {
        return Err("The download doesn't match its checksum.".into());
    }
    Ok(())
}

fn download(source: &Source, manifest: Manifest) {
    match download_to_disk(source, &manifest) {
        Ok(path) => set_status(Status::Ready { manifest, path }),
        Err(e) => set_status(Status::Failed(e)),
    }
}

fn download_to_disk(source: &Source, m: &Manifest) -> Result<PathBuf, String> {
    let path = download_path(m).ok_or("No folder for downloads.")?;
    let part = path.with_extension("exe.part");
    std::fs::create_dir_all(path.parent().ok_or("No folder for downloads.")?)
        .map_err(|e| format!("Could not save the update: {e}"))?;
    set_status(Status::Downloading {
        manifest: m.clone(),
        done: 0,
    });
    let response = agent(source, DOWNLOAD_TIMEOUT)
        .get(&m.url)
        .call()
        .map_err(|e| format!("Could not download the update: {e}"))?;
    let mut body = response
        .into_body()
        .into_with_config()
        .limit(m.size + 1)
        .reader();
    let mut file =
        std::fs::File::create(&part).map_err(|e| format!("Could not save the update: {e}"))?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut done = 0u64;
    let mut shown = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let result = loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) => break Err(format!("Could not download the update: {e}")),
        };
        done += n as u64;
        if done > m.size {
            break Err("The download is larger than it should be.".into());
        }
        hash.update(&buf[..n]);
        if let Err(e) = file.write_all(&buf[..n]) {
            break Err(format!("Could not save the update: {e}"));
        }
        if done - shown >= 512 * 1024 {
            shown = done;
            set_status(Status::Downloading {
                manifest: m.clone(),
                done,
            });
        }
    };
    drop(file);
    let checked = result.and_then(|()| {
        if done != m.size {
            Err("The download was cut short.".to_string())
        } else if update_format::hex(hash.finish().as_ref()) != m.sha256 {
            Err("The download doesn't match its checksum: not installing it.".to_string())
        } else {
            Ok(())
        }
    });
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &path).map_err(|e| format!("Could not save the update: {e}"))?;
    Ok(path)
}

/// Deletes setups for this version or older, and unfinished downloads.
fn clean_downloads() {
    let Some(dir) = updates_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = match name
            .strip_prefix("Recvrve-")
            .and_then(|n| n.strip_suffix("-setup.exe"))
        {
            Some(version) => !update_format::is_newer(version, CURRENT),
            None => name.ends_with(".part"),
        };
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The app is ending: a downloaded update installs now.
pub fn on_exit() {
    let Status::Ready { path, .. } = status() else {
        return;
    };
    let relaunch = RELAUNCH.load(Ordering::Relaxed);
    if let Err(e) = run_setup(&path, relaunch) {
        eprintln!("could not start the update {}: {e}", path.display());
    }
}

#[cfg(windows)]
fn run_setup(path: &Path, relaunch: bool) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let mut command = std::process::Command::new(path);
    // /UPDATE: wait for this copy to end (see installer/recvrve.iss).
    command.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE"]);
    if relaunch {
        command.arg("/RELAUNCH");
    }
    if let Some(dir) = path.parent() {
        command.arg(format!("/LOG={}", dir.join("setup.log").display()));
    }
    command
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn run_setup(path: &Path, relaunch: bool) -> std::io::Result<()> {
    // Only Windows has a setup program; a test server run ends here.
    eprintln!(
        "update ready: would run {} (relaunch: {relaunch})",
        path.display()
    );
    Ok(())
}

/// Holds a named mutex while the app runs, which the setup waits on before replacing it.
#[cfg(windows)]
pub fn hold_running_mutex() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *const core::ffi::c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut core::ffi::c_void;
    }
    let name: Vec<u16> = RUNNING_MUTEX.encode_utf16().chain([0]).collect();
    // The handle stays open until the process ends, which releases it.
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null
    // attributes are allowed.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    }
}

#[cfg(not(windows))]
pub fn hold_running_mutex() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_round_trip() {
        for m in [Mode::Automatic, Mode::Ask, Mode::Off] {
            assert_eq!(Mode::from_u8(m.to_u8()), m);
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Mode>(&json).unwrap(), m);
        }
        assert_eq!(serde_json::to_string(&Mode::Ask).unwrap(), "\"ask\"");
    }

    #[test]
    fn the_built_in_key_is_empty_or_a_key() {
        let key = PUBLIC_KEY.trim();
        if !key.is_empty() {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(key)
                .unwrap();
            assert_eq!(bytes.len(), 32);
        }
    }
}
