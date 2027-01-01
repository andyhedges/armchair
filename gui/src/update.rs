//! Keeps the app up to date with its releases on GitHub.
//!
//! A new version is downloaded and tried out next to the app while that runs.
//! It only takes the app's place as the app quits, because some systems object
//! to a running program being replaced.

use std::{
    env, fs, mem,
    path::{Path, PathBuf},
    process::Command,
    thread::{self, sleep},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use lgtv::download::{Downloader, Source};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::{VERSION, worker::Shared};

const LATEST: &str = "https://api.github.com/repos/andyhedges/armchair/releases/latest";
/// Where people can download the app themselves.
pub const PAGE: &str = "https://github.com/andyhedges/armchair/releases/latest";
const CHECK: Duration = Duration::from_secs(60 * 60);

/// The release's file for this system, and the app inside it. They are made by
/// `.github/workflows/build.yml`.
pub const FILES: Option<(&str, &str)> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some(("armchair-macos-arm64.zip", "Armchair Remote.app"))
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some(("armchair-windows-x64.zip", "armchair-remote.exe"))
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(("armchair-linux-x64.tar.gz", "armchair-remote"))
} else {
    None
};
/// Where the program is in a Mac app.
const MAC_PROGRAM: &str = "Contents/MacOS/armchair-remote";

#[derive(Default)]
pub enum Update {
    #[default]
    None,
    Ready(Ready),
    /// There is a new version, but it cannot be installed.
    Failed {
        version: String,
        reason: String,
    },
}

/// A new version that works on this computer.
pub struct Ready {
    pub version: String,
    /// The app that it replaces.
    pub installed: PathBuf,
    /// Where it waits, in a folder of its own.
    pub new: PathBuf,
}

/// A new version as it was released.
pub struct Download {
    pub version: String,
    pub archive: Vec<u8>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// Look for new versions on a thread, until there is one.
pub fn start(shared: Shared) {
    let Some(installed) = env::current_exe().ok().and_then(installed) else {
        return;
    };
    thread::spawn(move || {
        // Windows cannot delete the last version until it has quit.
        let _ = fs::remove_dir_all(folder(&installed));
        loop {
            // There may be no connection, so problems can wait for next time.
            if let Ok(Some(download)) = fetch(LATEST, VERSION) {
                let update = match prepare(&installed, &download) {
                    Ok(ready) => Update::Ready(ready),
                    Err(e) => Update::Failed {
                        version: download.version,
                        reason: format!("{e:#}"),
                    },
                };
                shared.update(|state| state.update = update);
                return;
            }
            sleep(CHECK);
        }
    });
}

/// What to replace to update this program: on a Mac, the app that it is in.
/// There is nothing if it was only built to try it out.
fn installed(program: PathBuf) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let app = program.ancestors().nth(3)?;
        (app.extension()? == "app").then(|| app.to_owned())
    } else {
        let is_cargos = program.parent()?.join("deps").is_dir();
        (!is_cargos).then_some(program)
    }
}

/// Where to prepare an update. Being next to the app, it is on the same disk,
/// and can only be made where the app can be replaced.
fn folder(installed: &Path) -> PathBuf {
    installed.with_file_name(".armchair-remote-update")
}

/// Download the latest release, if it is later than `current`.
pub fn fetch(url: &str, current: &str) -> Result<Option<Download>> {
    let internet = Downloader::new(Source::Internet);
    let release: Release = serde_json::from_slice(&internet.get(url)?)?;
    let version = release.tag_name.trim_start_matches('v');
    if parse(version) <= parse(current) {
        return Ok(None);
    }
    let (file, _) = FILES.context("there are no releases for this system")?;
    let mut assets = release.assets.into_iter();
    let asset = assets
        .find(|asset| asset.name == file)
        .with_context(|| format!("the release has no {file}"))?;
    let archive = internet.get_large(&asset.browser_download_url)?;
    let hash: String = Sha256::digest(&archive)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        asset.digest == Some(format!("sha256:{hash}")),
        "the download is damaged"
    );
    Ok(Some(Download {
        version: version.into(),
        archive,
    }))
}

/// The numbers in a version such as 1.2.3.
fn parse(version: &str) -> Option<[u32; 3]> {
    let parts = version.split('.').map(|part| part.parse().ok());
    parts.collect::<Option<Vec<_>>>()?.try_into().ok()
}

/// Unpack a new version and check that it starts.
pub fn prepare(installed: &Path, download: &Download) -> Result<Ready> {
    let folder = folder(installed);
    let _ = fs::remove_dir_all(&folder);
    let result = unpack(&folder, download);
    if result.is_err() {
        let _ = fs::remove_dir_all(&folder);
    }
    Ok(Ready {
        version: download.version.clone(),
        installed: installed.to_owned(),
        new: result?,
    })
}

fn unpack(folder: &Path, download: &Download) -> Result<PathBuf> {
    let (file, app) = FILES.context("there are no releases for this system")?;
    fs::create_dir_all(folder).context("the app's folder cannot be changed")?;
    let archive = folder.join(file);
    fs::write(&archive, &download.archive)?;
    let mut command = if cfg!(target_os = "macos") {
        // This is what packs it, and keeps the app's signature intact.
        let mut ditto = Command::new("/usr/bin/ditto");
        ditto.args(["-x", "-k"]).arg(&archive).arg(folder);
        ditto
    } else {
        let mut tar = Command::new(tar());
        tar.arg("-xf").arg(&archive).arg("-C").arg(folder);
        tar
    };
    let unpacked = hide(&mut command).output().context("could not unpack it")?;
    ensure!(unpacked.status.success(), "could not unpack it");

    // It could need a later system than this one.
    let new = folder.join(app);
    let program = if cfg!(target_os = "macos") {
        new.join(MAC_PROGRAM)
    } else {
        new.clone()
    };
    let reply = hide(Command::new(program).arg("--version")).output();
    let reply = reply.context("it does not start on this computer")?;
    ensure!(
        reply.status.success() && String::from_utf8_lossy(&reply.stdout).trim() == download.version,
        "it does not start on this computer"
    );
    Ok(new)
}

/// On Windows, only the system's own `tar` is sure to read zip files.
fn tar() -> PathBuf {
    match env::var_os("SystemRoot") {
        Some(windows) if cfg!(windows) => Path::new(&windows).join("System32").join("tar.exe"),
        _ => "tar".into(),
    }
}

/// Keep Windows from opening a terminal for a command.
fn hide(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

impl Ready {
    /// Put the new version in the app's place. If that fails, the app stays.
    pub fn install(&self) -> Result<()> {
        let folder = self.new.parent().context("the update has no folder")?;
        let old = folder.join("old");
        fs::rename(&self.installed, &old)?;
        if let Err(e) = fs::rename(&self.new, &self.installed) {
            fs::rename(&old, &self.installed)?;
            return Err(e.into());
        }
        // On Windows, this has to wait until the new version starts.
        let _ = fs::remove_dir_all(folder);
        Ok(())
    }

    fn open(&self) -> Result<()> {
        let mut command = if cfg!(target_os = "macos") {
            // This one is still running, so ask for another.
            let mut open = Command::new("/usr/bin/open");
            open.arg("-n").arg(&self.installed);
            open
        } else {
            Command::new(&self.installed)
        };
        command.spawn()?;
        Ok(())
    }
}

/// Finish an update as the app quits, and open the app again if asked to.
pub fn finish(update: &mut Update, reopen: bool) {
    let Update::Ready(ready) = mem::take(update) else {
        return;
    };
    // There is no window left to report problems in. The app is still there,
    // and tries again the next time.
    let _ = ready.install();
    if reopen {
        let _ = ready.open();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_as_numbers() {
        for (earlier, later) in [
            ("0.2.0", "0.2.1"),
            ("0.9.0", "0.10.0"),
            ("0.10.9", "1.0.0"),
            // Nothing unexpected counts as later.
            ("nightly", "0.0.1"),
            ("0.3", "0.0.1"),
            ("0.3.0-beta", "0.0.1"),
        ] {
            assert!(parse(earlier) < parse(later), "{earlier}, {later}");
        }
        assert!(parse(VERSION).is_some());
    }

    #[test]
    fn only_replaces_an_installed_app() {
        // This test is in Cargo's own folder.
        let test = env::current_exe().unwrap();
        let program = test.parent().unwrap().with_file_name("armchair-remote");
        assert_eq!(installed(program), None);

        let (program, app) = if cfg!(target_os = "macos") {
            (
                format!("/Applications/TV.app/{MAC_PROGRAM}"),
                "/Applications/TV.app",
            )
        } else {
            (
                "/home/ann/bin/armchair-remote".into(),
                "/home/ann/bin/armchair-remote",
            )
        };
        assert_eq!(installed(program.into()), Some(app.into()));
    }
}
