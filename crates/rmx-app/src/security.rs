//! What the lock at the front of a pane's bar says: what the session is encrypted with, how the
//! server was recognised, and what the connection settled on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rmx_display::TlsDetails;
use rmx_ssh::{SshClient, SshSecurity};
use rmx_ui::widgets::{Detail, PaneSecurity};

/// How a server's key or certificate came to be trusted, by host and port, for every hop of one
/// connection attempt.
#[derive(Clone, Debug, Default)]
pub struct Recognitions(Arc<Mutex<HashMap<(String, u16), Recognised>>>);

impl Recognitions {
    pub fn note(&self, host: &str, port: u16, how: Recognised) {
        if let Ok(mut seen) = self.0.lock() {
            seen.insert((host.to_owned(), port), how);
        }
    }

    pub fn of(&self, host: &str, port: u16) -> Option<Recognised> {
        self.0.lock().ok()?.get(&(host.to_owned(), port)).copied()
    }
}

/// How a server's key or certificate came to be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recognised {
    /// The vault had it already.
    Saved,
    /// The user trusted it just now, and the vault keeps it from now on.
    SavedNow,
    /// The user allowed it for this session only.
    Once,
}

impl Recognised {
    fn trusted(self) -> bool {
        self != Self::Once
    }

    fn say(self, what: &str) -> String {
        match self {
            Self::Saved => format!("Its {what} matches the one saved in the vault"),
            Self::SavedNow => format!("You trusted its {what}, now saved in the vault"),
            Self::Once => format!("You allowed its {what} for this session only"),
        }
    }
}

/// An SSH session, to `host:port`, through `jumps` if any.
pub fn ssh(
    client: &SshClient,
    recognitions: &Recognitions,
    jumps: &[String],
) -> Option<PaneSecurity> {
    let security = client.security()?;
    let recognised = recognitions.of(client.host(), client.port());
    Some(ssh_detail(&security, recognised, jumps))
}

fn ssh_detail(
    security: &SshSecurity,
    recognised: Option<Recognised>,
    jumps: &[String],
) -> PaneSecurity {
    let mut detail = Detail::new("Encrypted with SSH");
    if let Some(recognised) = recognised {
        detail = detail.row("Server", recognised.say("host key"));
    }
    detail = detail
        .row(
            "Host key",
            format!("{} {}", security.host_key_algorithm, security.host_key_fingerprint),
        )
        .row("Key exchange", &security.kex)
        .row("Cipher", &security.cipher)
        .row("Integrity", integrity(&security.mac));
    if !jumps.is_empty() {
        detail = detail.row("Through", jumps.join(", "));
    }
    PaneSecurity { encrypted: true, trusted: recognised.is_some_and(Recognised::trusted), detail }
}

/// A cipher such as ChaCha20-Poly1305 or AES-GCM authenticates what it encrypts, and negotiates
/// no MAC of its own.
fn integrity(mac: &str) -> String {
    if mac == "none" { "Built into the cipher".to_owned() } else { mac.to_owned() }
}

/// A session over TLS, as RDP or VNC's VeNCrypt run it.
pub fn tls(
    protocol: &str,
    details: &TlsDetails,
    recognised: Option<Recognised>,
    login: Option<&str>,
    tunnel: Option<&str>,
) -> PaneSecurity {
    let mut detail = Detail::new(format!("Encrypted with {} ({protocol})", details.version));
    if let Some(recognised) = recognised {
        detail = detail.row("Server", recognised.say("certificate"));
    }
    detail = detail
        .row("Certificate", format!("SHA-256 {}", short_hex(&details.certificate_sha256)))
        .row("Cipher suite", &details.cipher_suite);
    if let Some(login) = login {
        detail = detail.row("Login", login);
    }
    if let Some(tunnel) = tunnel {
        detail = detail.row("Through", format!("an SSH tunnel to {tunnel}"));
    }
    PaneSecurity { encrypted: true, trusted: recognised.is_some_and(Recognised::trusted), detail }
}

/// A session that is not encrypted itself, inside an SSH tunnel that is.
pub fn tunnelled(protocol: &str, tunnel: &str, recognised: Option<Recognised>) -> PaneSecurity {
    let mut detail = Detail::new("Encrypted by an SSH tunnel");
    if let Some(recognised) = recognised {
        detail = detail.row("Tunnel", recognised.say("host key"));
    }
    let detail = detail.row("Through", tunnel.to_owned()).row(
        "Beyond it",
        format!("{protocol} itself is not encrypted, from {tunnel} on to the server"),
    );
    PaneSecurity { encrypted: true, trusted: recognised.is_some_and(Recognised::trusted), detail }
}

/// What the bar says for a session known to cross the network unencrypted.
pub fn unencrypted(why: &str) -> PaneSecurity {
    let detail = Detail::new("Not encrypted")
        .row("Why", why)
        .row("Risk", "Anyone on the network between here and the server can see and change it");
    PaneSecurity { encrypted: false, trusted: false, detail }
}

/// A RustDesk session, which encrypts end to end once the peer is reached.
pub fn rustdesk(verified: bool) -> PaneSecurity {
    let peer = if verified {
        "Its identity was confirmed by the RustDesk server"
    } else {
        "Its identity was not checked: no key was set for the RustDesk server"
    };
    let detail = Detail::new("Encrypted end to end (RustDesk)").row("Peer", peer);
    PaneSecurity { encrypted: true, trusted: verified, detail }
}

/// `ab:cd:…:ef`, the first and last bytes of a fingerprint, as is enough to compare by eye.
fn short_hex(bytes: &[u8; 32]) -> String {
    let hex: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}:\u{2026}:{}", hex[..4].join(":"), hex[28..].join(":"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(security: &PaneSecurity) -> HashMap<&str, &str> {
        security.detail.rows.iter().map(|(label, value)| (label.as_str(), value.as_str())).collect()
    }

    fn ssh_security() -> SshSecurity {
        SshSecurity {
            kex: "curve25519-sha256".to_owned(),
            cipher: "chacha20-poly1305@openssh.com".to_owned(),
            mac: "none".to_owned(),
            host_key_algorithm: "ssh-ed25519".to_owned(),
            host_key_fingerprint: "SHA256:abc".to_owned(),
        }
    }

    #[test]
    fn an_ssh_session_says_how_its_server_was_recognised_and_what_it_settled_on() {
        let security = ssh_detail(&ssh_security(), Some(Recognised::Saved), &[]);
        assert!(security.encrypted && security.trusted);
        assert_eq!(security.detail.title, "Encrypted with SSH");
        let rows = rows(&security);
        assert_eq!(rows["Server"], "Its host key matches the one saved in the vault");
        assert_eq!(rows["Host key"], "ssh-ed25519 SHA256:abc");
        assert_eq!(rows["Cipher"], "chacha20-poly1305@openssh.com");
        assert_eq!(rows["Integrity"], "Built into the cipher");
        assert!(!rows.contains_key("Through"));
    }

    #[test]
    fn a_key_allowed_once_is_encrypted_but_not_trusted() {
        let jumps = ["bastion:22".to_owned()];
        let security = ssh_detail(&ssh_security(), Some(Recognised::Once), &jumps);
        assert!(security.encrypted && !security.trusted);
        assert_eq!(rows(&security)["Through"], "bastion:22");
    }

    #[test]
    fn a_tls_session_names_its_version_suite_and_certificate() {
        let details = TlsDetails {
            version: "TLS 1.3".to_owned(),
            cipher_suite: "TLS13_AES_256_GCM_SHA384".to_owned(),
            certificate_sha256: [0xab; 32],
        };
        let security = tls("RDP", &details, Some(Recognised::SavedNow), None, Some("jump:22"));
        assert!(security.trusted);
        assert_eq!(security.detail.title, "Encrypted with TLS 1.3 (RDP)");
        let rows = rows(&security);
        assert_eq!(rows["Certificate"], "SHA-256 ab:ab:ab:ab:\u{2026}:ab:ab:ab:ab");
        assert_eq!(rows["Server"], "You trusted its certificate, now saved in the vault");
        assert_eq!(rows["Through"], "an SSH tunnel to jump:22");
    }

    #[test]
    fn recognitions_are_kept_by_host_and_port() {
        let seen = Recognitions::default();
        seen.note("a", 22, Recognised::Saved);
        seen.note("a", 2222, Recognised::Once);
        assert_eq!(seen.of("a", 22), Some(Recognised::Saved));
        assert_eq!(seen.of("a", 2222), Some(Recognised::Once));
        assert_eq!(seen.of("b", 22), None);
    }
}
