//! Logging in to the gateway over HTTP: NTLM where the gateway offers it, else Basic.
//!
//! The first request goes without a login; each 401 the gateway answers is read for what it
//! offers and answered by [`Login::answer`]. NTLM runs in-process on `sspi`, as CredSSP does
//! for the session, and needs every leg on the one connection.
//!
//! Negotiate is not spoken, neither as Kerberos nor as NTLM inside SPNEGO: a gateway that
//! offers only it is refused, saying so. It would come in as another [`State`], stepped like
//! NTLM's. NTLM sends no channel binding, so a gateway that requires Extended Protection for
//! Authentication turns it down.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sspi::{
    AuthIdentity, AuthIdentityBuffers, BufferType, ClientRequestFlags, CredentialUse,
    DataRepresentation, Ntlm, SecurityBuffer, SecurityStatus, Sspi as _, SspiImpl as _, Username,
};

use crate::RdpError;

/// The login for the gateway, through the steps of the scheme it settles on.
pub(super) struct Login<'a> {
    user: &'a str,
    password: &'a str,
    /// The service principal NTLM names, `HTTP/` and the gateway's host.
    target: String,
    state: State,
}

enum State {
    /// Nothing sent yet.
    Unsent,
    /// The user name and password went in the clear, in TLS.
    Basic,
    /// NTLM's negotiate message went, and `authenticated` once its authenticate message did.
    Ntlm { ntlm: Box<Ntlm>, credentials: Option<AuthIdentityBuffers>, authenticated: bool },
}

impl<'a> Login<'a> {
    pub(super) fn new(user: &'a str, password: &'a str, gateway_host: &str) -> Self {
        Self { user, password, target: format!("HTTP/{gateway_host}"), state: State::Unsent }
    }

    /// The `Authorization` to send after a 401 that offered `challenges`, each the value of a
    /// `WWW-Authenticate` header. A login the gateway already had is [`RdpError::GatewayLogin`].
    pub(super) fn answer(&mut self, challenges: &[&str]) -> Result<String, RdpError> {
        let challenges: Vec<&str> = challenges.iter().flat_map(|value| split_list(value)).collect();
        match &mut self.state {
            State::Unsent => {
                if challenges.iter().any(|challenge| token(challenge, "NTLM").is_some()) {
                    let mut ntlm = Box::new(Ntlm::new());
                    let identity = AuthIdentity {
                        username: Username::parse(self.user)
                            .or_else(|_| Username::new(self.user, None))
                            .map_err(|error| failed("the user name", error))?,
                        password: self.password.to_owned().into(),
                    };
                    let credentials = ntlm
                        .acquire_credentials_handle()
                        .with_credential_use(CredentialUse::Outbound)
                        .with_auth_data(&identity)
                        .execute(&mut *ntlm)
                        .map_err(|error| failed("NTLM", error))?
                        .credentials_handle;
                    let mut state = State::Ntlm { ntlm, credentials, authenticated: false };
                    let message = step(&mut state, &self.target, &[])?;
                    self.state = state;
                    return Ok(format!("NTLM {}", STANDARD.encode(message)));
                }
                if challenges.iter().any(|challenge| token(challenge, "Basic").is_some()) {
                    self.state = State::Basic;
                    let login = STANDARD.encode(format!("{}:{}", self.user, self.password));
                    return Ok(format!("Basic {login}"));
                }
                let offered: Vec<&str> = challenges
                    .iter()
                    .filter_map(|challenge| challenge.split_whitespace().next())
                    .collect();
                Err(RdpError::Gateway(if offered.is_empty() {
                    "it asks for a login without saying how".to_owned()
                } else {
                    format!(
                        "it asks for a login by {}, where rmx has NTLM and Basic",
                        offered.join(", ")
                    )
                }))
            },
            State::Ntlm { authenticated: false, .. } => {
                let challenge = challenges
                    .iter()
                    .find_map(|challenge| token(challenge, "NTLM"))
                    .filter(|challenge| !challenge.is_empty())
                    .ok_or(RdpError::GatewayLogin)?;
                let challenge = STANDARD
                    .decode(challenge)
                    .map_err(|error| failed("NTLM's challenge", error))?;
                let message = step(&mut self.state, &self.target, &challenge)?;
                if let State::Ntlm { authenticated, .. } = &mut self.state {
                    *authenticated = true;
                }
                Ok(format!("NTLM {}", STANDARD.encode(message)))
            },
            State::Basic | State::Ntlm { authenticated: true, .. } => Err(RdpError::GatewayLogin),
        }
    }

    /// Whether the request to send next must go on the connection the last answer came on, as
    /// NTLM's authenticate message must follow its challenge.
    pub(super) fn needs_the_same_connection(&self) -> bool {
        matches!(self.state, State::Ntlm { authenticated: true, .. })
    }
}

/// One leg of NTLM: its message after the gateway's `input`, empty for the first.
fn step(state: &mut State, target: &str, input: &[u8]) -> Result<Vec<u8>, RdpError> {
    let State::Ntlm { ntlm, credentials, .. } = state else { unreachable!("only NTLM steps") };
    let mut input = [SecurityBuffer::new(input.to_vec(), BufferType::Token)];
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let mut builder = ntlm
        .initialize_security_context()
        .with_credentials_handle(credentials)
        .with_context_requirements(
            ClientRequestFlags::ALLOCATE_MEMORY
                | ClientRequestFlags::CONFIDENTIALITY
                | ClientRequestFlags::INTEGRITY
                | ClientRequestFlags::MUTUAL_AUTH,
        )
        .with_target_data_representation(DataRepresentation::Native)
        .with_input(&mut input)
        .with_output(&mut output);
    builder.target_name = Some(target);
    let result = ntlm
        .initialize_security_context_impl(&mut builder)
        .and_then(|mut generator| generator.resolve_to_result())
        .map_err(|error| failed("NTLM", error))?;
    match result.status {
        SecurityStatus::Ok | SecurityStatus::ContinueNeeded => {
            Ok(std::mem::take(&mut output[0].buffer))
        },
        status => Err(RdpError::Gateway(format!("NTLM stopped at {status:?}"))),
    }
}

/// What follows `scheme` in a challenge that names it, empty if nothing does.
fn token<'c>(challenge: &'c str, scheme: &str) -> Option<&'c str> {
    let (name, rest) = challenge.split_once(' ').unwrap_or((challenge, ""));
    name.eq_ignore_ascii_case(scheme).then(|| rest.trim())
}

/// The challenges in one `WWW-Authenticate` value, which may list several: split at the commas
/// outside quotes that start a new scheme, so `Basic realm="a", charset="b"` stays one.
fn split_list(value: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (at, char) in value.char_indices() {
        match char {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                pieces.push(start..at);
                start = at + 1;
            },
            _ => {},
        }
    }
    pieces.push(start..value.len());
    let mut challenges: Vec<std::ops::Range<usize>> = Vec::new();
    for range in pieces {
        let raw = &value[range.clone()];
        let piece = raw.trim();
        if piece.is_empty() {
            continue;
        }
        let begin = range.start + raw.len() - raw.trim_start().len();
        let end = begin + piece.len();
        // A piece that starts `name=` is a parameter of the scheme before it.
        let name = piece.split([' ', '=']).next().unwrap_or_default();
        let parameter = piece[name.len()..].starts_with('=') && !piece.ends_with('=');
        match challenges.last_mut() {
            Some(last) if parameter => last.end = end,
            _ => challenges.push(begin..end),
        }
    }
    challenges.into_iter().map(|range| &value[range]).collect()
}

fn failed(what: &str, error: impl std::fmt::Display) -> RdpError {
    RdpError::Gateway(format!("{what} failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_challenges_splits_by_scheme_and_keeps_their_parameters() {
        assert_eq!(
            split_list(r#"Negotiate, NTLM, Basic realm="a, b", charset="UTF-8""#),
            ["Negotiate", "NTLM", r#"Basic realm="a, b", charset="UTF-8""#]
        );
        assert_eq!(split_list("NTLM TlRMTVNTUAACAAAA=="), ["NTLM TlRMTVNTUAACAAAA=="]);
        assert_eq!(token("ntlm abc", "NTLM"), Some("abc"));
        assert_eq!(token("NTLMv2", "NTLM"), None);
    }

    #[test]
    fn ntlm_is_taken_over_basic_and_starts_with_its_negotiate_message() {
        let mut login = Login::new("CORP\\alice", "secret", "gw.corp");
        let answer = login.answer(&["Negotiate", "Basic realm=\"x\", NTLM"]).unwrap();
        let message = STANDARD.decode(answer.strip_prefix("NTLM ").unwrap()).unwrap();
        assert_eq!(&message[..12], b"NTLMSSP\0\x01\0\0\0", "an NTLM negotiate message");
        assert!(!login.needs_the_same_connection(), "a negotiate message can go on any");
        assert!(
            matches!(login.answer(&["NTLM"]), Err(RdpError::GatewayLogin)),
            "a challenge with no token is the login turned down"
        );
    }

    #[test]
    fn basic_sends_the_login_once() {
        let mut login = Login::new("CORP\\alice", "secret", "gw.corp");
        assert_eq!(login.answer(&["Basic realm=\"x\""]).unwrap(), "Basic Q09SUFxhbGljZTpzZWNyZXQ=");
        assert!(!login.needs_the_same_connection());
        assert!(matches!(login.answer(&["Basic realm=\"x\""]), Err(RdpError::GatewayLogin)));
    }

    #[test]
    fn a_gateway_offering_only_negotiate_is_told_what_rmx_has() {
        let error = Login::new("alice", "secret", "gw").answer(&["Negotiate"]).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("Negotiate") && error.contains("NTLM and Basic"), "{error}");
    }
}
