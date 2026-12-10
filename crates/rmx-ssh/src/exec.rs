use std::time::{Duration, Instant};

use russh::ChannelMsg;

use crate::client::SshClient;
use crate::error::Error;

/// What a command run with [`SshClient::exec`] printed, and how it went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecOutput {
    /// Its standard output, up to the limit asked for. Standard error is dropped.
    pub stdout: Vec<u8>,
    /// Whether it printed more than the limit, which is cut off.
    pub truncated: bool,
    /// Its exit status, if the server sent one.
    pub status: Option<u32>,
    /// How long the server took to open the channel: one round trip, with next to no work on the
    /// server, so a fair measure of the network's latency.
    pub open: Duration,
}

pub(crate) async fn exec(
    client: &SshClient,
    command: &str,
    limit: usize,
) -> Result<ExecOutput, Error> {
    let started = Instant::now();
    let mut channel = client.open_session_channel().await?;
    let open = started.elapsed();
    channel.exec(true, command).await.map_err(|e| client.classify(e))?;
    let mut output = ExecOutput { stdout: Vec::new(), truncated: false, status: None, open };
    let mut replied = false;
    // Everything is read to the end, past the limit too: a channel left unread holds up the
    // connection (see the crate docs).
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Success => replied = true,
            ChannelMsg::Failure if !replied => {
                return Err(Error::RequestDenied(String::from("exec")));
            },
            ChannelMsg::Data { data } => {
                let room = limit.saturating_sub(output.stdout.len());
                output.truncated |= data.len() > room;
                output.stdout.extend_from_slice(&data[..data.len().min(room)]);
            },
            ChannelMsg::ExitStatus { exit_status } => output.status = Some(exit_status),
            ChannelMsg::Close => break,
            _ => (),
        }
    }
    if output.status.is_none()
        && let Some(reason) = client.disconnect_reason()
    {
        return Err(Error::Disconnected(reason));
    }
    Ok(output)
}
