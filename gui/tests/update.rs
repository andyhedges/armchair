//! Updates a made-up app from a made-up release, using the real program.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
};

use lgtv_gui::{
    VERSION,
    update::{self, Download, FILES, Update},
};
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_armchair-remote");

/// The program in an app at this path.
fn program(app: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        app.join("Contents/MacOS/armchair-remote")
    } else {
        app.to_owned()
    }
}

/// Pack the real program as the releases do, or one with other contents.
fn pack(contents: Option<&[u8]>) -> Vec<u8> {
    let (file, app) = FILES.unwrap();
    let folder = TempDir::new().unwrap();
    let packed = folder.path().join("packed");
    let program = program(&packed.join(app));
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    // This keeps it a program.
    fs::copy(PROGRAM, &program).unwrap();
    if let Some(contents) = contents {
        fs::write(&program, contents).unwrap();
    }
    let archive = folder.path().join(file);
    let status = if cfg!(target_os = "macos") {
        let mut ditto = Command::new("ditto");
        ditto.args(["-c", "-k"]).arg(&packed).arg(&archive).status()
    } else if cfg!(windows) {
        let tar = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/tar.exe");
        let mut tar = Command::new(tar);
        tar.args(["-a", "-cf"]).arg(&archive);
        tar.arg("-C").arg(&packed).arg(".").status()
    } else {
        let mut tar = Command::new("tar");
        tar.arg("-czf").arg(&archive);
        tar.arg("-C").arg(&packed).arg(".").status()
    };
    assert!(status.unwrap().success());
    fs::read(archive).unwrap()
}

/// The real program, packed. That takes a while, so it is only done once.
fn real() -> Vec<u8> {
    static REAL: OnceLock<Vec<u8>> = OnceLock::new();
    REAL.get_or_init(|| pack(None)).clone()
}

/// Serve a release, and return where its description is.
fn release(version: &str, archive: Vec<u8>, digest: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (file, _) = FILES.unwrap();
    let description = serde_json::json!({
        "tag_name": format!("v{version}"),
        "assets": [
            {"name": "other.zip", "browser_download_url": "", "digest": null},
            {"name": file, "browser_download_url": format!("{url}/file"), "digest": digest},
        ],
    });
    thread::spawn(move || {
        for tcp in listener.incoming() {
            let mut tcp = BufReader::new(tcp.unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                tcp.read_line(&mut request).unwrap();
            }
            let body = if request.starts_with("GET /file ") {
                archive.clone()
            } else {
                description.to_string().into_bytes()
            };
            let length = body.len();
            let tcp = tcp.get_mut();
            write!(
                tcp,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            tcp.write_all(&body).unwrap();
        }
    });
    url
}

fn digest(archive: &[u8]) -> String {
    let hash = Sha256::digest(archive);
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hash}")
}

/// An app that is only a text file, in a folder of its own.
fn old_app() -> (TempDir, PathBuf) {
    let folder = TempDir::new().unwrap();
    let app = folder.path().join(FILES.unwrap().1);
    let program = program(&app);
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(program, "old").unwrap();
    (folder, app)
}

fn files(folder: &TempDir) -> usize {
    fs::read_dir(folder.path()).unwrap().count()
}

#[test]
fn only_an_installed_app_is_replaced() {
    assert_eq!(update::installed(PROGRAM.into()), None, "Cargo's own");
    let app = if cfg!(target_os = "macos") {
        Path::new("/Applications/TV.app")
    } else {
        Path::new("/home/ann/armchair-remote")
    };
    assert_eq!(update::installed(program(app)), Some(app.into()));
}

#[test]
fn a_new_version_takes_over_when_the_app_quits() {
    let archive = real();
    let url = release(VERSION, archive.clone(), &digest(&archive));
    let download = update::fetch(&url, "0.0.1").unwrap().unwrap();
    assert_eq!(download.version, VERSION);

    let (folder, app) = old_app();
    let ready = update::prepare(&app, &download).unwrap();
    assert_eq!(fs::read(program(&app)).unwrap(), b"old", "it is still open");

    let mut update = Update::Ready(ready);
    update::finish(&mut update, false);
    let reply = Command::new(program(&app)).arg("--version").output();
    let reply = String::from_utf8(reply.unwrap().stdout).unwrap();
    assert_eq!(reply.trim(), VERSION);
    assert_eq!(files(&folder), 1, "nothing is left over");
}

#[test]
fn only_later_and_undamaged_versions_are_used() {
    let archive = b"archive".to_vec();
    let url = release("0.3.0", archive.clone(), &digest(&archive));
    assert!(update::fetch(&url, "0.3.0").unwrap().is_none());
    assert!(update::fetch(&url, "0.10.0").unwrap().is_none());
    assert!(update::fetch(&url, "0.2.9").unwrap().is_some());

    let url = release("0.3.0", archive, &digest(b"something else"));
    assert!(update::fetch(&url, "0.2.9").is_err());
}

#[test]
fn the_app_stays_if_the_new_version_does_not_work() {
    let (folder, app) = old_app();
    for (version, archive) in [
        (VERSION, b"not an archive".to_vec()),
        (VERSION, pack(Some(b"not a program"))),
        // It is not what it says it is.
        ("99.0.0", real()),
    ] {
        let version = version.into();
        let download = Download { version, archive };
        assert!(update::prepare(&app, &download).is_err());
        assert_eq!(fs::read(program(&app)).unwrap(), b"old");
        assert_eq!(files(&folder), 1, "nothing is left over");
    }

    // The update can go missing while it waits.
    let (version, archive) = (VERSION.into(), real());
    let ready = update::prepare(&app, &Download { version, archive }).unwrap();
    fs::rename(&ready.new, folder.path().join("elsewhere")).unwrap();
    assert!(ready.install().is_err());
    assert_eq!(fs::read(program(&app)).unwrap(), b"old");
}
