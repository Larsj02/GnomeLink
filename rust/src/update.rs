//! New versions of the program and the addon. The server only passes files on, it does not decide what is genuine:
//! nothing is installed that is not signed with the key of the project (minisign). The signed comment names
//! file and version, so nobody can hand out an old version as a new one.

use minisign_verify::{PublicKey, Signature};
use serde_json::Value;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MOST: u64 = 200 << 20;

const OFFLINE: &str = "The update server can't be reached. Are you online?";
const DAMAGED: &str = "The download was damaged. Please try again.";
const FORGED: &str = "The download isn't signed by the makers of this app, so it wasn't installed.";
const STRANGE: &str = "The update server sent a strange answer.";

/// Asks a server that knows the newest version.
/// `GET /` answers `{"app": {"version": "1.2.3"}, "addon": {"version": "1.2.3"}}`,
/// `GET /download?asset=app` answers `{"url": "https://…", "signature": "the whole .minisig file"}`.
pub struct Update {
    url: String,
    key: PublicKey,
    agent: ureq::Agent,
}

/// "0.10.2" as numbers, so that 0.10 is newer than 0.9
fn numbers(version: &str) -> Option<Vec<u32>> {
    version.trim().split('.').map(|part| part.parse().ok()).collect()
}

/// Is there something newer? Always, if nothing is installed.
pub fn newer(latest: &str, installed: Option<&str>) -> bool {
    match (numbers(latest), installed.and_then(numbers)) {
        (Some(latest), Some(installed)) => latest > installed,
        (latest, None) => latest.is_some(),
        _ => false,
    }
}

/// Version of an installed addon
pub fn addon_version(addons: &Path, name: &str) -> Option<String> {
    let toc = fs::read(addons.join(name).join(format!("{name}.toc"))).ok()?;
    let toc = String::from_utf8_lossy(&toc).into_owned();
    let found = toc.lines().find_map(|line| line.trim_start_matches('\u{feff}').strip_prefix("## Version:"));
    Some(found.unwrap_or("?").trim().into())
}

impl Update {
    /// `key` is the public key of the project, the second line of its `minisign.pub`.
    pub fn new(url: &str, key: &str) -> Self {
        use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder().tls_config(tls)
            .https_only(url.starts_with("https:")) // also for the file itself
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(40)))
            .timeout_global(Some(Duration::from_secs(600)))
            .build().new_agent();
        Update { url: url.trim_end_matches('/').into(), key: PublicKey::from_base64(key).expect("a minisign key"), agent }
    }

    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut answer = self.agent.get(url).call().map_err(|_| OFFLINE.to_string())?;
        match answer.status().as_u16() {
            200 => answer.body_mut().with_config().limit(MOST).read_to_vec().map_err(|_| DAMAGED.into()),
            404 => Err("There is no download for this yet.".into()),
            _ => Err("The update server has a problem right now. Please try again later.".into()),
        }
    }

    fn ask(&self, path: &str) -> Result<Value, String> {
        serde_json::from_slice(&self.get(&format!("{}{path}", self.url))?).map_err(|_| STRANGE.into())
    }

    /// The newest versions, see [`Update`]
    pub fn latest(&self) -> Result<Value, String> {
        self.ask("/")
    }

    /// Loads one file of exactly this version. The version comes from [`Update::latest`].
    pub fn download(&self, asset: &str, version: &str) -> Result<Vec<u8>, String> {
        let found = self.ask(&format!("/download?asset={asset}"))?;
        let url = found["url"].as_str().ok_or(STRANGE)?;
        let signature = found["signature"].as_str().and_then(|text| Signature::decode(text).ok()).ok_or(FORGED)?;
        if signature.trusted_comment() != format!("{asset} {version}") {
            return Err(FORGED.into());
        }
        let data = self.get(url)?;
        self.key.verify(&data, &signature, false).map_err(|_| FORGED)?;
        Ok(data)
    }
}

/// Replaces the addon with the one in the archive. If something goes wrong, the old one stays.
pub fn install_addon(archive: &[u8], addons: &Path, name: &str) -> Result<(), String> {
    let (target, new, old) = (addons.join(name), addons.join(format!("{name}.new")), addons.join(format!("{name}.old")));
    if fs::symlink_metadata(&target).is_ok_and(|found| is_link(&found)) {
        return Err("The addon folder is a link to another folder, so it isn't replaced. Update it there.".into());
    }
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::PermissionDenied => format!("The addon can't be replaced in {}. Close WoW and try again. If that doesn't help, your user needs write access there.", addons.display()),
        _ => format!("The addon can't be installed: {error}"),
    };
    let clear = |folder: &Path| if folder.exists() { fs::remove_dir_all(folder) } else { Ok(()) };
    clear(&new).map_err(failed)?;
    if let Err(problem) = unpack(archive, &new, name) {
        let _ = clear(&new);
        return Err(failed(problem));
    }
    let swap = || -> io::Result<()> {
        if target.exists() {
            clear(&old)?;
            fs::rename(&target, &old)?;
        }
        fs::rename(&new, &target).inspect_err(|_| {
            let _ = fs::rename(&old, &target);
        })
    };
    let result = swap().map_err(failed);
    let _ = clear(&new);
    if result.is_ok() {
        let _ = clear(&old);
    }
    result
}

fn is_link(found: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    found.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT: junctions too
}

/// What is in the folder `name` of the archive goes to `to`. Nothing else may be in there.
fn unpack(archive: &[u8], to: &Path, name: &str) -> io::Result<()> {
    let bad = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text.to_string());
    let mut zip = zip::ZipArchive::new(io::Cursor::new(archive)).map_err(|_| bad("the archive is damaged"))?;
    let mut left = MOST;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| bad("the archive is damaged"))?;
        let path: PathBuf = entry.enclosed_name().ok_or_else(|| bad("the archive has a wrong path"))?;
        let inside = path.strip_prefix(name).map_err(|_| bad("the archive has a wrong path"))?;
        let file = to.join(inside);
        if entry.is_dir() {
            fs::create_dir_all(&file)?;
            continue;
        }
        fs::create_dir_all(file.parent().unwrap_or(to))?;
        let size = io::copy(&mut entry.by_ref().take(left + 1), &mut fs::File::create(&file)?)?;
        left = left.checked_sub(size).ok_or_else(|| bad("the archive is too large"))?;
    }
    if to.join(format!("{name}.toc")).is_file() { Ok(()) } else { Err(bad("the archive has no addon")) }
}

/// Saves an NSIS installer made by Tauri and starts it. It ends the app, replaces it and starts it again.
/// `hidden`: without any window, and the app gets the argument `--tray` afterwards.
pub fn start_installer(data: &[u8], cache: &Path, name: &str, hidden: bool) -> Result<(), String> {
    let start = || -> io::Result<()> {
        fs::create_dir_all(cache)?;
        let file = cache.join(format!("{name}-setup.exe"));
        let mut out = fs::File::create(&file)?;
        out.write_all(data)?;
        out.sync_all()?;
        drop(out);
        std::process::Command::new(&file).args(if hidden { &["/S", "/UPDATE", "/R", "/ARGS", "--tray"][..] } else { &["/P", "/UPDATE", "/R"] }).spawn().map(drop)
    };
    start().map_err(|error| format!("The installer can't be started: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const ADDON: &str = "Test";

    fn packed(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// Answers one after the other and remembers the addresses.
    fn server(answers: Vec<(u16, Vec<u8>)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            answers.into_iter().map(|(status, body)| {
                let (mut stream, _) = listener.accept().unwrap();
                let (mut request, mut part) = (Vec::new(), [0; 1024]);
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    let size = stream.read(&mut part).unwrap();
                    request.extend(&part[..size]);
                }
                write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
                String::from_utf8_lossy(&request).split(' ').nth(1).unwrap().to_string()
            }).collect()
        });
        (url, thread)
    }

    #[test]
    fn compares_versions_as_numbers() {
        assert!(newer("0.10.0", Some("0.9.2")) && newer("1.0.0", None) && newer("1.0.0", Some("?")));
        assert!(!newer("1.0.0", Some("1.0.0")) && !newer("0.9.9", Some("1.0.0")) && !newer("x", Some("1.0.0")) && !newer("x", None));
    }

    /// The answer of the server for a file, signed with this key
    fn offer(keys: &minisign::KeyPair, data: &[u8], sent: &[u8], comment: &str) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let signature = minisign::sign(Some(&keys.pk), &keys.sk, data, Some(comment), None).unwrap().to_string();
        let (file, _) = server(vec![(200, sent.into())]);
        server(vec![(200, serde_json::json!({"url": format!("{file}/x"), "signature": signature}).to_string().into())])
    }

    fn key(keys: &minisign::KeyPair) -> String {
        keys.pk.to_base64()
    }

    #[test]
    fn only_signed_files_count() {
        let keys = || minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let (own, other) = (keys(), keys());
        let load = |keys, sent, comment| {
            let (url, seen) = offer(keys, b"abc", sent, comment);
            let result = Update::new(&url, &key(&own)).download("addon", "1.2.0");
            assert_eq!(seen.join().unwrap(), ["/download?asset=addon"]);
            result
        };
        assert_eq!(load(&own, b"abc", "addon 1.2.0").unwrap(), b"abc");
        assert_eq!(load(&own, b"abd", "addon 1.2.0").unwrap_err(), FORGED, "changed file");
        assert_eq!(load(&other, b"abc", "addon 1.2.0").unwrap_err(), FORGED, "someone else's key");
        assert_eq!(load(&own, b"abc", "addon 1.1.0").unwrap_err(), FORGED, "an old version");
        assert_eq!(load(&own, b"abc", "app 1.2.0").unwrap_err(), FORGED, "another file");
        let (url, _) = server(vec![(200, br#"{"url":"http://127.0.0.1:1/x","sha256":"00"}"#.to_vec())]);
        assert_eq!(Update::new(&url, &key(&own)).download("addon", "1.2.0").unwrap_err(), FORGED, "no signature");
    }

    #[test]
    fn the_signed_comment_cannot_be_changed() {
        let own = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let signature = minisign::sign(Some(&own.pk), &own.sk, &b"abc"[..], Some("addon 1.1.0"), None).unwrap().to_string();
        let (file, _) = server(vec![(200, b"abc".to_vec())]);
        let answer = serde_json::json!({"url": format!("{file}/x"), "signature": signature.replace("1.1.0", "1.2.0")});
        let (url, _) = server(vec![(200, answer.to_string().into())]);
        assert_eq!(Update::new(&url, &key(&own)).download("addon", "1.2.0").unwrap_err(), FORGED);
    }

    #[test]
    fn problems_are_explained() {
        const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"; // from the minisign manual
        for (status, text) in [(502, "problem"), (404, "no download")] {
            let (url, _) = server(vec![(status, b"{}".to_vec())]);
            assert!(Update::new(&url, KEY).latest().unwrap_err().contains(text));
        }
        assert_eq!(Update::new("http://127.0.0.1:1", KEY).latest().unwrap_err(), OFFLINE);
    }

    #[test]
    fn replaces_the_addon() {
        let home = tempfile::tempdir().unwrap();
        let addons = home.path();
        assert_eq!(addon_version(addons, ADDON), None);
        install_addon(&packed(&[("Test/Test.toc", "## Title: x\r\n## Version: 0.8.2\r\n"), ("Test/Old.lua", "")]), addons, ADDON).unwrap();
        assert_eq!(addon_version(addons, ADDON).as_deref(), Some("0.8.2"));
        install_addon(&packed(&[("Test/Test.toc", "## Version: 0.9.0"), ("Test/Libs/New.lua", "")]), addons, ADDON).unwrap();
        assert_eq!(addon_version(addons, ADDON).as_deref(), Some("0.9.0"));
        assert!(!addons.join("Test/Old.lua").exists() && addons.join("Test/Libs/New.lua").exists());
        assert_eq!(fs::read_dir(addons).unwrap().count(), 1, "nothing left over");
    }

    #[test]
    fn a_bad_archive_changes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let addons = home.path().join("AddOns");
        fs::create_dir_all(addons.join("Test")).unwrap();
        fs::write(addons.join("Test/Test.toc"), "## Version: 1.0.0").unwrap();
        let toc = ("Test/Test.toc", "## Version: 2.0.0");
        for archive in [b"broken".to_vec(), packed(&[toc, ("Test/../../evil.lua", "")]), packed(&[toc, ("Other/x.lua", "")]), packed(&[("Test/x.lua", "")])] {
            assert!(install_addon(&archive, &addons, ADDON).is_err());
            assert_eq!(addon_version(&addons, ADDON).as_deref(), Some("1.0.0"));
            assert_eq!(fs::read_dir(&addons).unwrap().count(), 1);
            assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn an_open_file_keeps_the_old_addon() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = tempfile::tempdir().unwrap();
        install_addon(&packed(&[("Test/Test.toc", "## Version: 1.0.0")]), home.path(), ADDON).unwrap();
        let open = fs::OpenOptions::new().read(true).share_mode(1).open(home.path().join("Test/Test.toc")).unwrap();
        let next = packed(&[("Test/Test.toc", "## Version: 2.0.0")]);
        assert!(install_addon(&next, home.path(), ADDON).unwrap_err().contains("Close WoW"));
        assert_eq!(addon_version(home.path(), ADDON).as_deref(), Some("1.0.0"));
        drop(open);
        install_addon(&next, home.path(), ADDON).unwrap();
    }

    #[test]
    fn a_linked_addon_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let (project, addons) = (home.path().join("project"), home.path().join("AddOns"));
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&addons).unwrap();
        fs::write(project.join("mine.lua"), "x").unwrap();
        assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(addons.join("Test")).arg(&project).output().unwrap().status.success());
        assert!(install_addon(&packed(&[("Test/Test.toc", "")]), &addons, ADDON).unwrap_err().contains("link"));
        assert!(project.join("mine.lua").exists());
    }
}
