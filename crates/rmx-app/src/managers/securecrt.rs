//! SecureCRT's sessions: a session's `.ini` file in its `Sessions` folder, where the folders
//! around it are its folders, or the XML file "Export Settings" writes, where they are `<key>`s.
//!
//! A session file has a setting a line, `S:"Hostname"=web01` for text and `D:"Port"=00000016`
//! for a number in hex; `Z:"…"=00000002` is followed by that many lines of its own, and binary
//! settings by lines of hex. In the XML a `<dword>` is in decimal. Folders hand down no login.

use std::collections::HashMap;

use rmx_ui::Protocol;

use super::xml::{self, Node};
use super::{App, Export, Session, draft, sealed};

/// The files of a `Sessions` folder that are not sessions: each folder's order, and the settings
/// new sessions start from.
const NOT_SESSIONS: [&str; 3] = ["__FolderData__", "Default", "Default_LocalShell"];

/// A setting of a session.
enum Value {
    Text(String),
    Number(u32),
}

/// A session's settings, by their lowercase names.
type Settings = HashMap<String, Value>;

/// Whether `text` is a session file of SecureCRT's.
pub(super) fn is_session(text: &str) -> bool {
    text.lines().any(|line| line.starts_with("S:\"") || line.starts_with("D:\""))
}

/// Whether `text` is the XML of SecureCRT's settings.
pub(super) fn is_xml(text: &str) -> bool {
    text.contains("<VanDyke")
}

/// Whether the session file named `name` (without `.ini`) is not a session.
pub(super) fn is_not_session(name: &str) -> bool {
    NOT_SESSIONS.iter().any(|skipped| skipped.eq_ignore_ascii_case(name))
}

/// The session file `name` (without `.ini`), in `group`.
pub(super) fn read_session(name: &str, group: &str, text: &str) -> Export {
    let mut settings = Settings::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((kind, rest)) = line.split_once(":\"") else { continue };
        let Some((key, value)) = rest.split_once("\"=") else { continue };
        let value = value.trim_end_matches('\r');
        let key = key.to_lowercase();
        match kind {
            "S" => {
                settings.insert(key, Value::Text(value.to_owned()));
            },
            "D" => {
                if let Ok(number) = u32::from_str_radix(value.trim(), 16) {
                    settings.insert(key, Value::Number(number));
                }
            },
            // So many lines of text follow, which are not settings even if they look like one.
            "Z" => {
                let count = usize::from_str_radix(value.trim(), 16).unwrap_or(0);
                lines.by_ref().take(count).for_each(drop);
            },
            _ => (),
        }
    }
    one(name, group, &settings)
}

/// The sessions of the XML SecureCRT exports its settings as.
pub(super) fn read_xml(text: &str) -> Result<Export, String> {
    let root = xml::parse(text)?;
    let sessions = root
        .children
        .iter()
        .find(|key| key.name == "key" && key.attribute("name") == Some("Sessions"))
        .ok_or("It is SecureCRT's, but has no sessions")?;
    let mut export = Export::new(App::SecureCrt);
    folder(sessions, &mut Vec::new(), &mut export);
    Ok(export)
}

/// The sessions in the `<key>` of a folder, whose path is `path`.
fn folder<'a>(key: &'a Node, path: &mut Vec<&'a str>, export: &mut Export) {
    for child in key.children.iter().filter(|child| child.name == "key") {
        let name = child.attribute("name").unwrap_or("");
        if path.is_empty() && is_not_session(name) {
            continue;
        }
        // A session has a host setting, even if empty; a folder does not.
        let is_session = child
            .children
            .iter()
            .any(|value| value.name == "string" && value.attribute("name") == Some("Hostname"));
        if !is_session {
            path.push(name);
            folder(child, path, export);
            path.pop();
            continue;
        }
        let mut settings = Settings::new();
        for value in &child.children {
            let Some(key) = value.attribute("name") else { continue };
            let value = match value.name.as_str() {
                "string" => Value::Text(value.text.clone()),
                "dword" => match value.text.trim().parse() {
                    Ok(number) => Value::Number(number),
                    Err(_) => continue,
                },
                _ => continue,
            };
            settings.insert(key.to_lowercase(), value);
        }
        let group = super::group_path(path.iter().copied());
        let one = one(name, &group, &settings);
        export.sessions.extend(one.sessions);
        export.skipped.extend(one.skipped);
    }
}

/// An export of the one session `name`.
fn one(name: &str, group: &str, settings: &Settings) -> Export {
    let mut export = Export::new(App::SecureCrt);
    match session(name, group, settings) {
        Ok(session) => export.sessions.push(session),
        Err(reason) => export.skipped.push((name.to_owned(), reason)),
    }
    export
}

fn session(name: &str, group: &str, settings: &Settings) -> Result<Session, String> {
    let text = |key: &str| match settings.get(key) {
        Some(Value::Text(text)) => text.trim(),
        _ => "",
    };
    let number = |key: &str| match settings.get(key) {
        Some(Value::Number(number)) => u16::try_from(*number).ok(),
        _ => None,
    };
    let kind = text("protocol name");
    let (protocol, port) = match kind.to_lowercase().as_str() {
        "ssh2" => (Protocol::Ssh, "[ssh2] port"),
        "ssh1" => (Protocol::Ssh, "[ssh1] port"),
        "telnet" => (Protocol::Telnet, "port"),
        "rdp" => (Protocol::Rdp, "port"),
        "" => return Err("It has no protocol".to_owned()),
        _ => return Err(format!("A {kind} session, which rmx does not open")),
    };
    let host = text("hostname");
    if host.is_empty() {
        return Err("It has no host to connect to".to_owned());
    }
    let mut session = draft(protocol, name, group, host, number(port), text("username"));
    let mut notes = Vec::new();
    if !text("password v2").is_empty() || !text("password").is_empty() {
        notes.push(sealed(App::SecureCrt));
    }
    if protocol == Protocol::Ssh {
        let key = [text("identity filename v2"), text("identity filename")]
            .into_iter()
            .find(|key| !key.is_empty())
            .unwrap_or("");
        // `path::rawkey` and the like say what kind of key it is.
        let key = key.split_once("::").map_or(key, |(path, _)| path);
        super::key_file(&mut session, key);
    }
    let firewall = text("firewall name");
    if !firewall.is_empty() && !firewall.eq_ignore_ascii_case("none") {
        notes.push(format!("The firewall {firewall} is not used: rmx connects directly"));
    }
    Ok(Session { draft: session, notes })
}
