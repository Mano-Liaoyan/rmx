//! MobaXterm's sessions, as "Export all sessions" writes them to a `.mxtsessions` file, and as
//! `MobaXterm.ini` keeps them.
//!
//! Each `[Bookmarks…]` section is a folder, its path in `SubRep` with `\` between folders. Every
//! other line of it is a session, `name=#icon#type%host%port%user%…#look#…`. Folders hand down
//! no login. A user of `[name]` is a credential of the `[Credentials]` section, `name=user:…`.

use std::collections::HashMap;

use rmx_ui::Protocol;

use super::{App, Export, Session, draft, sealed};

/// What MobaXterm writes in place of the characters its format uses itself.
const ESCAPES: [(&str, &str); 8] = [
    ("__PIPE__", "|"),
    ("__DBLQUO__", "\""),
    ("__PTVIRG__", ";"),
    ("__PERCENT__", "%"),
    ("__DIEZE__", "#"),
    ("__QUOTE__", "'"),
    ("__LBRACKET__", "["),
    ("__RBRACKET__", "]"),
];

/// Where the settings of an SSH session are, among its `%`-separated fields.
const SSH_COMMAND: usize = 7;
const SSH_GATEWAY_HOST: usize = 8;
const SSH_GATEWAY_PORT: usize = 9;
const SSH_GATEWAY_USER: usize = 10;
const SSH_KEY: usize = 14;

/// The sections of an `.ini` file, in order, each with its lines in order.
type Sections<'a> = Vec<(&'a str, Vec<(&'a str, &'a str)>)>;

/// Whether `text` is MobaXterm's: it has a section of sessions.
pub(super) fn is_mobaxterm(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.get(..10).is_some_and(|start| start.eq_ignore_ascii_case("[bookmarks"))
    })
}

pub(super) fn read(text: &str) -> Export {
    let sections = sections(text);
    // `name=user:password`, the password sealed.
    let credentials: HashMap<String, (&str, bool)> = entries(&sections, "Credentials")
        .map(|(name, value)| {
            let (user, password) = value.split_once(':').unwrap_or((value, ""));
            (name.trim().to_lowercase(), (user.trim(), !password.trim().is_empty()))
        })
        .collect();
    // Keyed `user@host`, after the protocol and port in newer versions.
    let passwords: Vec<String> =
        entries(&sections, "Passwords").map(|(key, _)| key.to_lowercase()).collect();

    let mut export = Export::new(App::MobaXterm);
    for (section, lines) in &sections {
        if !section.get(..9).is_some_and(|start| start.eq_ignore_ascii_case("bookmarks")) {
            continue;
        }
        let group = lines
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("SubRep"))
            .map_or(String::new(), |(_, path)| super::group_path(path.split('\\')));
        for &(key, value) in lines {
            if key.eq_ignore_ascii_case("SubRep") || key.eq_ignore_ascii_case("ImgNum") {
                continue;
            }
            let Some(fields) = session_fields(value) else { continue };
            let name = unescape(key.trim());
            match session(&name, &group, &fields, &credentials, &passwords) {
                Ok(session) => export.sessions.push(session),
                Err(reason) => export.skipped.push((name, reason)),
            }
        }
    }
    export
}

fn sections(text: &str) -> Sections<'_> {
    let mut sections: Sections<'_> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            sections.push((name.trim(), Vec::new()));
        } else if let Some((key, value)) = line.split_once('=')
            && let Some((_, lines)) = sections.last_mut()
        {
            lines.push((key, value));
        }
    }
    sections
}

/// The lines of the sections named `wanted`, in any case.
fn entries<'s, 'a>(
    sections: &'s Sections<'a>,
    wanted: &'s str,
) -> impl Iterator<Item = (&'a str, &'a str)> + 's {
    sections
        .iter()
        .filter(move |(name, _)| name.eq_ignore_ascii_case(wanted))
        .flat_map(|(_, lines)| lines.iter().copied())
}

/// The `%`-separated settings of a session line, the type first; none for a line that is not one.
fn session_fields(value: &str) -> Option<Vec<String>> {
    let mut parts = value.trim().split('#');
    if !parts.next()?.is_empty() {
        return None;
    }
    let _icon = parts.next()?;
    Some(parts.next()?.split('%').map(|field| unescape(field.trim())).collect())
}

fn session(
    name: &str,
    group: &str,
    fields: &[String],
    credentials: &HashMap<String, (&str, bool)>,
    passwords: &[String],
) -> Result<Session, String> {
    let field = |index: usize| {
        let text = fields.get(index).map_or("", String::as_str);
        if matches!(text, "<none>" | "<default>") { "" } else { text }
    };
    let protocol = match field(0) {
        "0" => Protocol::Ssh,
        "1" => Protocol::Telnet,
        "4" => Protocol::Rdp,
        "5" => Protocol::Vnc,
        "6" => Protocol::Ftp,
        "7" => Protocol::Sftp,
        "2" => return Err("An rlogin session, which rmx does not open".to_owned()),
        "3" => return Err("An XDMCP session, which rmx does not open".to_owned()),
        "8" => return Err("A serial session: rmx does not read MobaXterm's".to_owned()),
        _ => return Err("A kind of session rmx does not open".to_owned()),
    };
    let host = field(1);
    if host.is_empty() {
        return Err("It has no host to connect to".to_owned());
    }
    let mut notes = Vec::new();
    let user = field(3);
    let login = match user.strip_prefix('[').and_then(|user| user.strip_suffix(']')) {
        Some(credential) => match credentials.get(&credential.to_lowercase()) {
            Some(&(login, password)) => {
                if password {
                    notes.push(sealed(App::MobaXterm));
                }
                login
            },
            None => {
                notes.push(format!(
                    "It logs in with the stored credential {credential}, which is not in this \
                     file: rmx asks who to log in as"
                ));
                ""
            },
        },
        None => user,
    };
    if !user.is_empty() && login == user {
        let saved = format!("{}@{}", user.to_lowercase(), host.to_lowercase());
        if passwords.iter().any(|key| key.ends_with(&saved)) {
            notes.push(sealed(App::MobaXterm));
        }
    }
    let mut session = draft(protocol, name, group, host, field(2).parse().ok(), login);
    if protocol == Protocol::Ssh {
        let command = field(SSH_COMMAND);
        if !command.is_empty() {
            notes.push(format!("It runs {command} on connecting: rmx does not"));
        }
        let gateway = field(SSH_GATEWAY_HOST);
        if !gateway.is_empty() {
            let user = field(SSH_GATEWAY_USER);
            let user = if user.is_empty() { String::new() } else { format!("{user}@") };
            let port = field(SSH_GATEWAY_PORT);
            let port =
                if port.is_empty() || port == "22" { String::new() } else { format!(":{port}") };
            notes.push(format!(
                "The SSH gateway {user}{gateway}{port} is not used: save it as a connection and \
                 pick it to jump through"
            ));
        }
        super::key_file(&mut session, field(SSH_KEY));
    }
    Ok(Session { draft: session, notes })
}

fn unescape(text: &str) -> String {
    let mut text = text.to_owned();
    for (escaped, plain) in ESCAPES {
        if text.contains(escaped) {
            text = text.replace(escaped, plain);
        }
    }
    text
}
