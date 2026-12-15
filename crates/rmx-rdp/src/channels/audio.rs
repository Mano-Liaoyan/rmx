//! Sound from the session, over the static `rdpsnd` channel and the `AUDIO_PLAYBACK_DVC` dynamic
//! channel, played through the system's default output device.
//!
//! Wave blocks arrive and are decoded on the session's thread; the playback backend plays them on
//! threads of its own. With no output device the session goes on silently, and the backend logs
//! why and keeps looking for one.

use ironrdp_connector::{ClientConnector, Config};
use ironrdp_dvc::DrdynvcClient;
use ironrdp_rdpsnd::client::{Rdpsnd, RdpsndDvc};
use ironrdp_rdpsnd_native::cpal::RdpsndBackend;

/// Where the session's sound plays.
///
/// Playing it on the server, which `INFO_REMOTECONSOLEAUDIO` asks for, would be a third choice
/// here once `ironrdp-connector` can set that flag: [`configure`] would set it, and leave audio
/// playback off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioPlayback {
    /// On this computer.
    #[default]
    Here,
    /// Nowhere.
    Off,
}

/// What the audio channels are asked to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioOptions {
    pub playback: AudioPlayback,
}

impl AudioOptions {
    fn plays_here(&self) -> bool {
        self.playback == AudioPlayback::Here
    }
}

/// Tells the server, in the connection's settings, whether to send the session's sound.
pub(crate) fn configure(options: &AudioOptions, config: &mut Config) {
    config.enable_audio_playback = options.plays_here();
}

/// Opens both channels when the sound plays here. Windows 8 and later use the dynamic one, older
/// servers the static one, and each has a backend of its own, which opens the output device only
/// once sound arrives.
pub(crate) fn register(
    options: &AudioOptions,
    connector: &mut ClientConnector,
    dynamic: &mut DrdynvcClient,
) {
    if options.plays_here() {
        dynamic.attach_dynamic_channel(RdpsndDvc::new(Box::new(RdpsndBackend::new())));
        connector.attach_static_channel(Rdpsnd::new(Box::new(RdpsndBackend::new())));
    }
}
