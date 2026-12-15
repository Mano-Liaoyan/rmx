//! Exports of other connection managers: MobaXterm, SecureCRT and Remote Desktop Manager, read
//! into connection forms for the import preview.
//!
//! Each format keeps its folders, which become folders under the one the preview names, and the
//! logins its folders hand down, which become folder logins that the connections in them inherit.
//! What rmx has no setting for is named in the notes. Saved passwords are never read: each of
//! these apps encrypts them with a key of its own, so rmx asks for them instead.

use std::path::{Path, PathBuf};

use rmx_ui::Protocol;
use rmx_ui::widgets::{AuthKind, ConnectionDraft, ImportLogin};

use crate::background::off_main;

mod mobaxterm;
mod rdm;
mod securecrt;
mod xml;

/// Which app an export is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    MobaXterm,
    SecureCrt,
    Rdm,
}

impl App {
    pub fn name(self) -> &'static str {
        match self {
            App::MobaXterm => "MobaXterm",
            App::SecureCrt => "SecureCRT",
            App::Rdm => "Remote Desktop Manager",
        }
    }
}

/// A connection an export makes, and what of it does not carry over.
#[derive(Debug)]
pub struct Session {
    pub draft: ConnectionDraft,
    pub notes: Vec<String>,
}

/// What a file of an export makes.
#[derive(Debug)]
pub struct Export {
    pub app: App,
    /// Each in the folder its `draft.group` names, `/` between folders, under the import's own.
    pub sessions: Vec<Session>,
    /// The logins folders hand down, each folder by its path as the sessions' groups have it.
    pub logins: Vec<ImportLogin>,
    /// What is not a connection rmx makes: its name, and why.
    pub skipped: Vec<(String, String)>,
}

/// One file of an import, by its name, and what came of reading it.
#[derive(Debug)]
pub struct ReadExport {
    pub source: String,
    pub result: Result<Export, String>,
}

impl Export {
    fn new(app: App) -> Self {
        Self { app, sessions: Vec::new(), logins: Vec::new(), skipped: Vec::new() }
    }
}

/// The export `name` holds, whichever of the three apps wrote it. A SecureCRT session file is
/// the one session `name`.
pub fn read(name: &str, bytes: &[u8]) -> Result<Export, String> {
    let text = text(bytes);
    if text.trim_start().starts_with('<') {
        if securecrt::is_xml(&text) {
            return securecrt::read_xml(&text);
        }
        if rdm::is_xml(&text) {
            return rdm::read_xml(&text);
        }
    } else if mobaxterm::is_mobaxterm(&text) {
        // Before JSON, as its first section starts as a JSON array does.
        return Ok(mobaxterm::read(&text));
    } else if rdm::is_json(&text) {
        return rdm::read_json(&text);
    } else if securecrt::is_session(&text) {
        return Ok(securecrt::read_session(name, "", &text));
    }
    Err("It is not an export of MobaXterm, SecureCRT or Remote Desktop Manager".to_owned())
}

/// Whether `path` names a file only these apps write, to take it when dropped on a window.
pub fn is_export(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("mxtsessions") || ext.eq_ignore_ascii_case("rdm")
    })
}

/// Read every export of `paths`. A folder stands for the SecureCRT sessions in and below it,
/// each in the folder it is in there. Reads files, so never on the main thread.
pub fn read_paths(paths: &[PathBuf]) -> Vec<ReadExport> {
    off_main("reading exports");
    let mut read = Vec::new();
    for path in paths {
        if path.is_dir() {
            let before = read.len();
            sessions_folder(path, &mut Vec::new(), &mut read);
            if read.len() == before {
                let result = Err("There are no SecureCRT sessions in it".to_owned());
                read.push(ReadExport { source: source_name(path), result });
            }
        } else {
            let name = path.file_stem().map(|stem| stem.to_string_lossy()).unwrap_or_default();
            let result = std::fs::read(path)
                .map_err(|err| err.to_string())
                .and_then(|bytes| self::read(&name, &bytes));
            read.push(settled(source_name(path), result));
        }
    }
    read
}

/// The session files in `dir`, which is at `path` under the folder picked, and below it.
fn sessions_folder(dir: &Path, path: &mut Vec<String>, read: &mut Vec<ReadExport>) {
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(Result::ok).map(|entry| entry.path()).collect(),
        Err(err) => {
            read.push(ReadExport { source: source_name(dir), result: Err(err.to_string()) });
            return;
        },
    };
    entries.sort();
    for entry in entries {
        let name = entry.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if entry.is_dir() {
            path.push(entry.file_name().map_or(name, |n| n.to_string_lossy().into_owned()));
            sessions_folder(&entry, path, read);
            path.pop();
            continue;
        }
        let ini = entry.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ini"));
        if !ini || securecrt::is_not_session(&name) {
            continue;
        }
        let group = group_path(path.iter().map(String::as_str));
        let result = std::fs::read(&entry).map_err(|err| err.to_string()).and_then(|bytes| {
            let text = text(&bytes);
            if securecrt::is_session(&text) {
                Ok(securecrt::read_session(&name, &group, &text))
            } else {
                Err("It is not a SecureCRT session".to_owned())
            }
        });
        let source =
            group_path(path.iter().map(String::as_str).chain([source_name(&entry).as_str()]));
        read.push(settled(source, result));
    }
}

/// A read export, its sessions' key files checked: one that is not on this computer is dropped,
/// as there is nothing to copy into the vault, and the session logs in with a password. So is
/// one in PuTTY's format, which rmx cannot read.
fn settled(source: String, result: Result<Export, String>) -> ReadExport {
    let result = result.map(|mut export| {
        for session in &mut export.sessions {
            let draft = &mut session.draft;
            if draft.auth != AuthKind::Key {
                continue;
            }
            // MobaXterm's name for the drive it runs from.
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned());
            let path = draft.key_path.replace("_CurrentDrive_", &drive);
            let putty =
                Path::new(&path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ppk"));
            if putty {
                session.notes.push(format!(
                    "The key file {path} is PuTTY's, which rmx cannot read: convert it to an \
                     OpenSSH key with PuTTYgen and pick that. Until then rmx asks for a password"
                ));
            } else if Path::new(&path).is_file() {
                draft.key_path = path;
                continue;
            } else {
                session.notes.push(format!(
                    "The key file {} is not on this computer: rmx asks for a password",
                    draft.key_path
                ));
            }
            draft.auth = AuthKind::default();
            draft.key_path.clear();
        }
        export
    });
    ReadExport { source, result }
}

/// What a file of this path is called in an import.
fn source_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.display().to_string())
}

/// Whether the folder `group` is `folder` or inside it, both as `a/b`.
pub fn within(group: &str, folder: &str) -> bool {
    group == folder || group.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// The login that the nearest of `logins`' folders hands down to a connection in `group`.
pub fn nearest_login<'a>(logins: &'a [ImportLogin], group: &str) -> Option<&'a ImportLogin> {
    logins
        .iter()
        .filter(|login| !login.username.is_empty() && within(group, &login.group))
        .max_by_key(|login| login.group.len())
}

/// The text of a file: UTF-8 or UTF-16 with or without a byte order mark, else Windows-1252,
/// which MobaXterm writes.
fn text(bytes: &[u8]) -> String {
    let utf16 = matches!(bytes, [0xff, 0xfe, ..] | [0xfe, 0xff, ..] | [_, 0, ..] | [0, _, ..]);
    if utf16 {
        return crate::rdp_file::decode(bytes);
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|&byte| windows_1252(byte)).collect(),
    }
}

/// What Windows-1252 has where Latin-1 has control characters.
const WINDOWS_1252: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

fn windows_1252(byte: u8) -> char {
    match byte {
        0x80..=0x9f => WINDOWS_1252[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// A form for `protocol` named `name` in `group`, connecting to `host` on `port`, or the
/// protocol's own without one, as `user`. A session with no user inherits its folder's.
fn draft(
    protocol: Protocol,
    name: &str,
    group: &str,
    host: &str,
    port: Option<u16>,
    user: &str,
) -> ConnectionDraft {
    let mut draft = ConnectionDraft::new(protocol);
    let host = host.trim();
    draft.name = if name.trim().is_empty() { host.to_owned() } else { name.trim().to_owned() };
    group.clone_into(&mut draft.group);
    host.clone_into(&mut draft.host);
    if let Some(port) = port.filter(|&port| port != 0) {
        draft.port = port.to_string();
    }
    let user = user.trim();
    match user.split_once('\\') {
        // `DOMAIN\user`: the domain is a setting of RDP's own.
        Some((domain, user)) if protocol == Protocol::Rdp => {
            domain.trim().clone_into(&mut draft.domain);
            user.trim().clone_into(&mut draft.username);
        },
        _ => user.clone_into(&mut draft.username),
    }
    draft.inherit = draft.username.is_empty();
    draft
}

/// Folders as `a/b`, from their names.
fn group_path<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> =
        names.into_iter().map(str::trim).filter(|name| !name.is_empty()).collect();
    names.join("/")
}

/// Log in with the key file at `path`, if there is one.
fn key_file(draft: &mut ConnectionDraft, path: &str) {
    let path = path.trim();
    if !path.is_empty() {
        draft.auth = AuthKind::Key;
        path.clone_into(&mut draft.key_path);
    }
}

/// The note for a password the app sealed with a key of its own.
fn sealed(app: App) -> String {
    format!(
        "The saved password is not imported: {} encrypts it with a key of its own. rmx asks for \
         it.",
        app.name()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOBAXTERM: &[u8] = include_bytes!("../tests/managers/mobaxterm.mxtsessions");
    const MOBAXTERM_1252: &[u8] = include_bytes!("../tests/managers/cp1252.mxtsessions");
    const SECURECRT_XML: &[u8] = include_bytes!("../tests/managers/securecrt-export.xml");
    const RDM_XML: &[u8] = include_bytes!("../tests/managers/rdm-export.rdm");
    const RDM_JSON: &[u8] = include_bytes!("../tests/managers/rdm-export.json");

    fn samples() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/managers")
    }

    fn login(group: &str, username: &str, domain: &str) -> ImportLogin {
        ImportLogin { group: group.into(), username: username.into(), domain: domain.into() }
    }

    fn session<'a>(export: &'a Export, name: &str) -> &'a Session {
        let found = export.sessions.iter().find(|session| session.draft.name == name);
        found.unwrap_or_else(|| panic!("no {name} in {:?}", export.sessions))
    }

    fn noted(session: &Session, text: &str) -> bool {
        session.notes.iter().any(|note| note.contains(text))
    }

    /// Protocol, group, host, port and user of a draft.
    fn target(session: &Session) -> (Protocol, &str, &str, &str, &str) {
        let draft = &session.draft;
        (draft.protocol, &draft.group, &draft.host, &draft.port, &draft.username)
    }

    #[test]
    fn a_mobaxterm_export_keeps_its_folders_and_what_rmx_opens() {
        let export = read("sessions", MOBAXTERM).unwrap();
        assert_eq!(export.app, App::MobaXterm);
        let names: Vec<&str> = export.sessions.iter().map(|s| s.draft.name.as_str()).collect();
        assert_eq!(names, ["Top box", "web#1", "desktop", "Router", "Mac", "Files"]);

        let top = session(&export, "Top box");
        assert_eq!(target(top), (Protocol::Ssh, "", "10.0.0.1", "22", "root"));
        assert!(!top.draft.inherit, "a session naming its user keeps it");
        assert!(top.notes.is_empty(), "{:?}", top.notes);

        let web = session(&export, "web#1");
        assert_eq!(
            target(web),
            (Protocol::Ssh, "Production", "web1.example.org", "2222", "deploy")
        );
        assert_eq!(web.draft.auth, AuthKind::Key);
        assert_eq!(web.draft.key_path, r"C:\Keys\deploy");
        assert!(web.draft.password.is_empty());
        assert!(noted(web, "password"), "{:?}", web.notes);
        assert!(noted(web, "bastion.example.org"), "{:?}", web.notes);
        assert!(noted(web, "uptime"), "{:?}", web.notes);

        let desktop = session(&export, "desktop");
        assert_eq!(
            target(desktop),
            (Protocol::Rdp, "Production", "winbox.corp.example", "3390", "alice")
        );
        assert_eq!(desktop.draft.domain, "CORP");

        let router = session(&export, "Router");
        assert_eq!(
            target(router),
            (Protocol::Telnet, "Production/Network", "192.168.1.1", "23", "admin")
        );
        let mac = session(&export, "Mac");
        assert_eq!(
            target(mac),
            (Protocol::Vnc, "Production/Network", "mac.example.com", "5901", "")
        );
        assert!(mac.draft.inherit);

        // A stored credential gives its user; its password stays behind.
        let files = session(&export, "Files");
        assert_eq!(
            target(files),
            (Protocol::Sftp, "Production/Network", "files.example.com", "22", "backup")
        );
        assert!(noted(files, "password"), "{:?}", files.notes);

        let skipped: Vec<&str> = export.skipped.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(skipped, ["Console", "Shell"]);
        assert!(export.skipped[0].1.contains("serial"), "{:?}", export.skipped);
        assert!(export.logins.is_empty(), "MobaXterm folders hand down no login");
    }

    #[test]
    fn a_mobaxterm_export_in_windows_1252_reads() {
        let export = read("old", MOBAXTERM_1252).unwrap();
        let printer = session(&export, "Drucker");
        assert_eq!(target(printer), (Protocol::Ssh, "B\u{fc}ro", "drucker.local", "22", ""));
        assert!(printer.draft.inherit);
    }

    #[test]
    fn a_securecrt_sessions_folder_is_its_folders_of_sessions() {
        let read = read_paths(&[samples().join("securecrt/Sessions")]);
        let sources: Vec<&str> = read.iter().map(|file| file.source.as_str()).collect();
        // The folders' own files and the settings new sessions start from are not sessions.
        assert_eq!(sources, ["Lab/console.ini", "Linux/web01.ini", "Windows/dc.ini", "router.ini"]);
        let sessions: Vec<&Session> =
            read.iter().flat_map(|file| &file.result.as_ref().unwrap().sessions).collect();
        assert!(read.iter().all(|file| file.result.as_ref().unwrap().app == App::SecureCrt));

        let console = read[0].result.as_ref().unwrap();
        assert!(console.sessions.is_empty());
        assert_eq!(console.skipped[0].0, "console");
        assert!(console.skipped[0].1.contains("Serial"), "{:?}", console.skipped);

        let web = sessions.iter().find(|s| s.draft.name == "web01").unwrap();
        assert_eq!(target(web), (Protocol::Ssh, "Linux", "web01.example.com", "2202", "deploy"));
        assert!(noted(web, "password"), "{:?}", web.notes);
        // Its key file is not on this computer, so there is no key to carry: it asks instead.
        assert_eq!(web.draft.auth, AuthKind::Password);
        assert!(web.draft.key_path.is_empty());
        assert!(noted(web, r"C:\Keys\web01"), "{:?}", web.notes);
        assert!(!noted(web, "firewall"), "None is no firewall: {:?}", web.notes);

        let dc = sessions.iter().find(|s| s.draft.name == "dc").unwrap();
        assert_eq!(target(dc), (Protocol::Rdp, "Windows", "dc01.corp.example", "3389", "admin"));
        assert_eq!(dc.draft.domain, "CORP");

        let router = sessions.iter().find(|s| s.draft.name == "router").unwrap();
        assert_eq!(target(router), (Protocol::Telnet, "", "10.1.1.1", "23", ""));
        assert!(router.draft.inherit);
        assert!(noted(router, "Office proxy"), "{:?}", router.notes);
        assert!(!noted(router, "password"), "{:?}", router.notes);
    }

    #[test]
    fn a_session_file_read_alone_is_that_session() {
        let path = samples().join("securecrt/Sessions/Linux/web01.ini");
        let export = read("web01", &std::fs::read(path).unwrap()).unwrap();
        let web = session(&export, "web01");
        assert_eq!(target(web), (Protocol::Ssh, "", "web01.example.com", "2202", "deploy"));
        // Read alone, the key file is not looked for yet.
        assert_eq!(web.draft.key_path, r"C:\Keys\web01");
    }

    #[test]
    fn a_key_file_on_this_computer_is_kept_to_carry_into_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("deploy");
        std::fs::write(&key, "PRIVATE").unwrap();
        let text = String::from_utf8_lossy(MOBAXTERM)
            .replace(r"C:\Keys\deploy", &key.display().to_string());
        let file = dir.path().join("sessions.mxtsessions");
        std::fs::write(&file, text).unwrap();
        assert!(is_export(&file));

        let read = read_paths(std::slice::from_ref(&file));
        let export = read[0].result.as_ref().unwrap();
        let web = session(export, "web#1");
        assert_eq!(web.draft.auth, AuthKind::Key);
        assert_eq!(Path::new(&web.draft.key_path), key);
        assert!(!noted(web, "key file"), "{:?}", web.notes);

        // A PuTTY key is not one rmx reads, so it is not carried either.
        let putty = dir.path().join("deploy.ppk");
        std::fs::write(&putty, "PuTTY-User-Key-File-3: ssh-ed25519").unwrap();
        let text = String::from_utf8_lossy(MOBAXTERM)
            .replace(r"C:\Keys\deploy", &putty.display().to_string());
        std::fs::write(&file, text).unwrap();
        let read = read_paths(&[file]);
        let web = session(read[0].result.as_ref().unwrap(), "web#1");
        assert_eq!(web.draft.auth, AuthKind::Password);
        assert!(web.draft.key_path.is_empty());
        assert!(noted(web, "PuTTYgen"), "{:?}", web.notes);
    }

    #[test]
    fn a_securecrt_xml_export_nests_its_folders() {
        let export = read("settings", SECURECRT_XML).unwrap();
        assert_eq!(export.app, App::SecureCrt);
        let names: Vec<&str> = export.sessions.iter().map(|s| s.draft.name.as_str()).collect();
        assert_eq!(names, ["edge-fw", "old-box", "RDPsession"], "Default is no session");

        let edge = session(&export, "edge-fw");
        assert_eq!(
            target(edge),
            (Protocol::Ssh, "Datacenter/Core & Edge", "fw.example.net", "2222", "netops")
        );
        assert!(noted(edge, "password"), "{:?}", edge.notes);
        let old = session(&export, "old-box");
        assert_eq!(target(old), (Protocol::Ssh, "Datacenter", "old.example.net", "22", ""));
        let rdp = session(&export, "RDPsession");
        assert_eq!(target(rdp), (Protocol::Rdp, "", "RDPhost", "3389", "rdp"));
        assert_eq!(rdp.draft.domain, "RDP");
        assert_eq!(export.skipped.len(), 1);
        assert_eq!(export.skipped[0].0, "rawsession");
        assert!(export.logins.is_empty(), "SecureCRT folders hand down no login");
    }

    #[test]
    fn an_rdm_export_maps_folder_credentials_to_folder_logins() {
        let export = read("export", RDM_XML).unwrap();
        assert_eq!(export.app, App::Rdm);
        assert_eq!(
            export.logins,
            [
                login("Customers/Contoso", "admin", "CONTOSO"),
                login("Customers/Fabrikam", "operator", "FABRIKAM")
            ]
        );

        // The inherited credential is the folder's login, its domain coming with it.
        let dc = session(&export, "DC01");
        assert_eq!(
            target(dc),
            (Protocol::Rdp, "Customers/Contoso", "dc01.contoso.local", "3389", "")
        );
        assert!(dc.draft.inherit);
        assert_eq!(dc.draft.domain, "CONTOSO");
        assert!(dc.notes.is_empty(), "{:?}", dc.notes);

        let jump = session(&export, "Jump host");
        assert_eq!(target(jump), (Protocol::Rdp, "Customers", "10.0.0.5", "3390", "bob"));
        assert_eq!(jump.draft.domain, "LAB");
        assert!(!jump.draft.inherit);
        assert!(jump.draft.password.is_empty());
        assert!(noted(jump, "password"), "{:?}", jump.notes);

        // A credential entry gives its user, not its password.
        let web = session(&export, "web");
        assert_eq!(
            target(web),
            (Protocol::Ssh, "Customers/Contoso/Linux", "web.contoso.local", "2222", "root")
        );
        assert!(!web.draft.inherit);
        assert!(noted(web, "password"), "{:?}", web.notes);

        // No login of its own: its folder's.
        let app = session(&export, "Fabrikam app");
        assert_eq!(
            target(app),
            (Protocol::Ssh, "Customers/Fabrikam", "app.fabrikam.local", "22", "")
        );
        assert!(app.draft.inherit);

        let lone = session(&export, "Lone & level");
        assert_eq!(target(lone), (Protocol::Ssh, "", "lone.example.net", "22", ""));
        assert!(noted(lone, "not in the export"), "{:?}", lone.notes);

        assert_eq!(export.sessions.len(), 5);
        assert_eq!(export.skipped.len(), 1);
        assert_eq!(export.skipped[0].0, "Portal");
        assert!(export.skipped[0].1.contains("WebBrowser"), "{:?}", export.skipped);
    }

    #[test]
    fn an_rdm_json_export_numbers_its_types() {
        let export = read("export", RDM_JSON).unwrap();
        assert_eq!(export.app, App::Rdm);
        assert_eq!(export.logins, [login("Lab", "labadmin", "")]);
        let build = session(&export, "build");
        assert_eq!(target(build), (Protocol::Ssh, "Lab", "build.lab.example", "2222", ""));
        assert!(build.draft.inherit);
        assert!(noted(build, "password"), "{:?}", build.notes);
        let desk = session(&export, "desk");
        assert_eq!(
            target(desk),
            (Protocol::Rdp, "Lab/Desktops", "desk.lab.example", "3389", "carol")
        );
        assert_eq!(desk.draft.domain, "LAB");
        let kiosk = session(&export, "kiosk");
        assert_eq!(target(kiosk), (Protocol::Vnc, "", "kiosk.lab.example", "5901", ""));
        assert_eq!(export.skipped.len(), 1);
        assert_eq!(nearest_login(&export.logins, "Lab/Desktops"), Some(&export.logins[0]));
        assert_eq!(nearest_login(&export.logins, "Laboratory"), None);
    }

    #[test]
    fn what_none_of_them_wrote_is_said() {
        for bytes in [
            &b"full address:s:box"[..],
            b"",
            b"<html><body/></html>",
            b"{\"a\": 1}",
            b"<RDMExport>",
        ] {
            assert!(read("x", bytes).is_err(), "{:?}", String::from_utf8_lossy(bytes));
        }
        let missing = read_paths(&[samples().join("missing.rdm")]);
        assert!(missing[0].result.is_err());
        let dir = tempfile::tempdir().unwrap();
        let empty = read_paths(&[dir.path().to_owned()]);
        assert_eq!(empty.len(), 1);
        assert!(empty[0].result.is_err());
    }
}
