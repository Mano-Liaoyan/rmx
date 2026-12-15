//! Remote Desktop Manager's entries, as it exports them to an `.rdm` file: XML, every entry a
//! `<Connection>` under `<RDMExport><Connections>` or `<ArrayOfConnection>`; or the same fields
//! as JSON, `{"Connections": […]}`, where an entry's type may be its number.
//!
//! An entry's folder is its `Group`, `\` between folders. A folder is an entry of its own, type
//! `Group`, whose `Group` ends in its own name; the login it hands down is its `GroupDetails`, or
//! the credential entry its `CredentialConnectionID` names. An entry with the inherited
//! credential takes its folder's login; one with a credential entry takes that one's user.

use std::collections::HashMap;

use rmx_ui::Protocol;
use rmx_ui::widgets::ImportLogin;
use serde_json::Value;

use super::xml::{self, Node};
use super::{App, Export, Session, draft, sealed};

/// The `CredentialConnectionID` of an entry that takes its folder's credentials.
const INHERITED: &str = "1310cf82-6fab-4b7a-9eea-3e2e451ca2cf";

/// Where an entry keeps its login, for each kind of entry rmx reads, with the fields of its
/// host, port and user there.
struct Kind {
    protocol: Protocol,
    /// The element the host and port are in; empty for the entry's own `Url`.
    block: &'static str,
    host: &'static str,
    port: &'static str,
}

const RDP: Kind = Kind { protocol: Protocol::Rdp, block: "RDP", host: "", port: "" };
const SSH: Kind =
    Kind { protocol: Protocol::Ssh, block: "Terminal", host: "Host", port: "HostPort" };
const TELNET: Kind =
    Kind { protocol: Protocol::Telnet, block: "Terminal", host: "Host", port: "HostPort" };
const VNC: Kind = Kind { protocol: Protocol::Vnc, block: "VNC", host: "Host", port: "Port" };

/// Whether `text` is an XML export of Remote Desktop Manager's.
pub(super) fn is_xml(text: &str) -> bool {
    text.contains("<RDMExport") || text.contains("<ArrayOfConnection")
}

/// Whether `text` is JSON, which of the three only Remote Desktop Manager exports.
pub(super) fn is_json(text: &str) -> bool {
    text.trim_start().starts_with(['{', '['])
}

pub(super) fn read_xml(text: &str) -> Result<Export, String> {
    let root = xml::parse(text)?;
    let mut entries = Vec::new();
    gather(&root, &mut entries);
    read(&entries)
}

pub(super) fn read_json(text: &str) -> Result<Export, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|err| format!("It is not JSON that can be read: {err}"))?;
    let list = match &value {
        Value::Array(list) => list,
        Value::Object(object) => match object.get("Connections") {
            Some(Value::Array(list)) => list,
            _ => return Err("It is JSON, but has no Connections".to_owned()),
        },
        _ => return Err("It is JSON, but has no Connections".to_owned()),
    };
    let entries: Vec<Node> = list.iter().map(|entry| node("Connection", entry)).collect();
    read(&entries.iter().collect::<Vec<_>>())
}

/// JSON as the elements the XML has.
fn node(name: &str, value: &Value) -> Node {
    let mut node = Node { name: name.to_owned(), ..Node::default() };
    match value {
        Value::Object(fields) => {
            node.children = fields.iter().map(|(key, value)| self::node(key, value)).collect();
        },
        Value::Array(items) => {
            node.children = items.iter().map(|item| self::node(name, item)).collect();
        },
        Value::String(text) => text.clone_into(&mut node.text),
        Value::Number(number) => node.text = number.to_string(),
        Value::Bool(on) => node.text = on.to_string(),
        Value::Null => (),
    }
    node
}

/// Every `<Connection>` below `node`.
fn gather<'a>(node: &'a Node, entries: &mut Vec<&'a Node>) {
    for child in &node.children {
        if child.name == "Connection" {
            entries.push(child);
        } else {
            gather(child, entries);
        }
    }
}

fn read(entries: &[&Node]) -> Result<Export, String> {
    if entries.is_empty() {
        return Err("It is Remote Desktop Manager's, but has no entries".to_owned());
    }
    let kind_of = |entry: &Node| entry.text_at("ConnectionType").unwrap_or("").to_owned();
    // Credential entries, by their lowercase ids.
    let credentials: HashMap<String, &Node> = entries
        .iter()
        .filter(|entry| matches!(kind_of(entry).as_str(), "Credential" | "26"))
        .filter_map(|entry| Some((entry.text_at("ID")?.to_lowercase(), *entry)))
        .collect();

    let mut export = Export::new(App::Rdm);
    for entry in entries {
        let kind = kind_of(entry);
        let name = entry.text_at("Name").unwrap_or("").to_owned();
        let group = super::group_path(entry.text_at("Group").unwrap_or("").split('\\'));
        let kind = match kind.as_str() {
            "Group" | "25" => {
                folder_login(entry, &group, &name, &credentials, &mut export);
                continue;
            },
            "Credential" | "26" => continue,
            "RDPConfigured" | "1" => RDP,
            "SSHShell" | "77" => SSH,
            "VNC" | "12" => VNC,
            "Telnet" => TELNET,
            "" => {
                export.skipped.push((name, "It has no type".to_owned()));
                continue;
            },
            other => {
                export.skipped.push((name, format!("A {other} entry, which rmx does not open")));
                continue;
            },
        };
        match session(entry, &kind, &name, &group, &credentials) {
            Ok(session) => export.sessions.push(session),
            Err(reason) => export.skipped.push((name, reason)),
        }
    }
    hand_down_domains(&mut export);
    Ok(export)
}

/// The login the folder entry `entry` hands down, if it has one.
fn folder_login(
    entry: &Node,
    group: &str,
    name: &str,
    credentials: &HashMap<String, &Node>,
    export: &mut Export,
) {
    // A folder's `Group` ends in its own name; older exports may leave it out.
    let group = if group.is_empty() { super::group_path([name]) } else { group.to_owned() };
    let linked = entry
        .text_at("CredentialConnectionID")
        .and_then(|id| credentials.get(&id.to_lowercase()))
        .and_then(|credential| credential.child("Credentials"));
    let Some(block) = entry.child("GroupDetails").filter(|block| user(block).is_some()).or(linked)
    else {
        return;
    };
    let (domain, username) = split_user(user(block).unwrap_or(""), block.text_at("Domain"));
    export.logins.push(ImportLogin { group, username, domain });
}

fn session(
    entry: &Node,
    kind: &Kind,
    name: &str,
    group: &str,
    credentials: &HashMap<String, &Node>,
) -> Result<Session, String> {
    let block = entry.child(kind.block);
    let at = |field: &str| block.and_then(|block| block.text_at(field));
    let url = entry.text_at("Url");
    let (host, port) = match at(kind.host).filter(|_| !kind.host.is_empty()) {
        Some(host) => (host.to_owned(), None),
        None => split_address(url.unwrap_or("")),
    };
    if host.is_empty() {
        return Err("It has no host to connect to".to_owned());
    }
    let port = at(kind.port)
        .filter(|_| !kind.port.is_empty())
        .or(entry.text_at("Port"))
        .and_then(|port| port.parse().ok())
        .or(port);

    let mut notes = Vec::new();
    let credential = entry.text_at("CredentialConnectionID").map(str::to_lowercase);
    let (login, domain) = match credential.as_deref() {
        Some(INHERITED) => (None, None),
        Some(id) => match credentials.get(id).and_then(|entry| entry.child("Credentials")) {
            Some(credential) => {
                if has_password(credential) {
                    notes.push(sealed(App::Rdm));
                }
                (user(credential), credential.text_at("Domain"))
            },
            None => {
                notes.push(
                    "Its credential entry is not in the export: rmx asks who to log in as"
                        .to_owned(),
                );
                (None, None)
            },
        },
        None => {
            if block.is_some_and(has_password)
                || entry.child("Credentials").is_some_and(has_password)
            {
                notes.push(sealed(App::Rdm));
            }
            (block.and_then(user), at("Domain"))
        },
    };
    let mut session = draft(kind.protocol, name, group, &host, port, login.unwrap_or(""));
    // A domain field of its own wins over one written before the user.
    if kind.protocol == Protocol::Rdp
        && let Some(domain) = domain.map(str::trim).filter(|domain| !domain.is_empty())
    {
        domain.clone_into(&mut session.domain);
    }
    Ok(Session { draft: session, notes })
}

/// The user of a block of login fields, in any case: `Terminal` spells it `Username`, the others
/// `UserName`.
fn user(block: &Node) -> Option<&str> {
    block.text_at("UserName")
}

/// Whether a block of login fields holds a password, sealed or, rarely, plain. Neither is
/// imported: rmx asks for it on connecting, and keeps what is typed in the vault.
fn has_password(block: &Node) -> bool {
    block.text_at("SafePassword").is_some() || block.text_at("Password").is_some()
}

/// `DOMAIN\user` into its domain and user, a domain field of its own winning.
fn split_user(user: &str, domain: Option<&str>) -> (String, String) {
    let (from_user, user) = user.trim().split_once('\\').unwrap_or(("", user.trim()));
    let domain = domain.map(str::trim).filter(|domain| !domain.is_empty()).unwrap_or(from_user);
    (domain.to_owned(), user.to_owned())
}

/// `host`, `host:port` or `[v6]:port`.
fn split_address(address: &str) -> (String, Option<u16>) {
    let address = address.trim();
    if let Some(rest) = address.strip_prefix('[')
        && let Some((host, after)) = rest.split_once(']')
    {
        return (host.to_owned(), after.strip_prefix(':').and_then(|port| port.parse().ok()));
    }
    match address.split_once(':') {
        Some((host, port)) if !port.contains(':') => (host.to_owned(), port.parse().ok()),
        _ => (address.to_owned(), None),
    }
}

/// An RDP connection taking its folder's login takes the folder's domain with it, as the
/// domain is a setting of the connection's own in rmx.
fn hand_down_domains(export: &mut Export) {
    for session in &mut export.sessions {
        let draft = &mut session.draft;
        if draft.protocol != Protocol::Rdp || !draft.inherit || !draft.domain.is_empty() {
            continue;
        }
        if let Some(login) = super::nearest_login(&export.logins, &draft.group) {
            login.domain.clone_into(&mut draft.domain);
        }
    }
}
