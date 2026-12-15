//! The graphics pipeline, the dynamic channel that carries the picture in place of the older
//! bitmap updates.

use ironrdp_connector::Config;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_egfx::client::{BitmapUpdate, GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::H264Decoder;
use ironrdp_egfx::pdu::{CapabilitySet, WireToSurface2Pdu};

/// What the graphics pipeline is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsPipelineOptions {
    /// Offer the pipeline, which always carries 32-bit color. Without it the server sends the
    /// older bitmap updates.
    pub enabled: bool,
    /// Offer H.264 (AVC420 and AVC444), where this system can decode it. Without it the server
    /// sends the pipeline's other codecs.
    pub h264: bool,
}

impl Default for GraphicsPipelineOptions {
    fn default() -> Self {
        Self { enabled: true, h264: true }
    }
}

/// Tells the server, in the connection's capabilities, whether the pipeline is offered.
pub(crate) fn configure(options: &GraphicsPipelineOptions, config: &mut Config) {
    // The graphics pipeline always carries 32-bit color, so a server whose listener caps the
    // older bitmap updates at 16-bit (the Windows Server default) still sends full color.
    config.support_dyn_vc_gfx_protocol = options.enabled;
}

pub(crate) fn register(options: &GraphicsPipelineOptions, dynamic: &mut DrdynvcClient) {
    if let Some(client) = client(options) {
        dynamic.attach_dynamic_channel(client);
    }
}

/// The pipeline `options` ask for, if they ask for one.
///
/// The pipeline offers the server only the capability sets its decoders can honor, so without
/// an H.264 decoder it leaves out every set that implies AVC.
fn client(options: &GraphicsPipelineOptions) -> Option<GraphicsPipelineClient> {
    if !options.enabled {
        return None;
    }
    let h264 = if options.h264 { h264_decoder() } else { None };
    Some(GraphicsPipelineClient::new(Box::<Pipeline>::default(), h264))
}

/// The Media Foundation H.264 transform Windows ships, which returns the picture's planes, so
/// AVC444 is offered as well as AVC420. `None` where it is missing, as on Windows N without the
/// Media Feature Pack.
#[cfg(windows)]
fn h264_decoder() -> Option<Box<dyn H264Decoder>> {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};

    // MS-RDPEGFX streams use BT.709 at full range.
    match MediaFoundationH264Decoder::new(YuvMatrix::Bt709Full) {
        Ok(decoder) => Some(Box::new(decoder)),
        Err(error) => {
            log::info!("graphics pipeline: no H.264 decoder, so no AVC is offered: {error}");
            None
        },
    }
}

/// No H.264 decoder is chosen for this system yet.
#[cfg(not(windows))]
fn h264_decoder() -> Option<Box<dyn H264Decoder>> {
    None
}

/// The pipeline's handler. [`ActiveStage`](ironrdp_session::ActiveStage) composites what the
/// pipeline decodes into the session's image, so the handler only logs what the server chose.
#[derive(Default)]
struct Pipeline {
    /// The codecs already logged, one bit per
    /// [`Codec1Type`](ironrdp_egfx::pdu::Codec1Type) value.
    codecs: u32,
    progressive: bool,
}

impl GraphicsPipelineHandler for Pipeline {
    fn on_capabilities_confirmed(&mut self, caps: &CapabilitySet) {
        log::info!("graphics pipeline: the server confirmed {caps:?}");
        // A protocol reset confirms again, and the codecs may change with it.
        *self = Self::default();
    }

    fn on_bitmap_updated(&mut self, update: &BitmapUpdate) {
        // Progressive tiles arrive decoded, as uncompressed; their own PDU names them.
        let bit = 1 << (update.codec_id as u32);
        if self.codecs & bit == 0 {
            self.codecs |= bit;
            log::info!("graphics pipeline: the server sends {:?}", update.codec_id);
        }
    }

    fn on_wire_to_surface2(&mut self, _pdu: &WireToSurface2Pdu) {
        if !self.progressive {
            self.progressive = true;
            log::info!("graphics pipeline: the server sends RemoteFX Progressive");
        }
    }
}

#[cfg(test)]
mod tests {
    use ironrdp_dvc::DvcProcessor;
    use ironrdp_egfx::pdu::{CapabilityVersion, GfxPdu};

    use super::*;

    /// The capability sets the pipeline `options` make advertises when its channel opens.
    fn advertised(options: &GraphicsPipelineOptions) -> Vec<CapabilityVersion> {
        let messages = client(options).unwrap().start(0).unwrap();
        let bytes = ironrdp_core::encode_vec(messages[0].as_ref()).unwrap();
        let GfxPdu::CapabilitiesAdvertise(advertise) =
            ironrdp_core::decode::<GfxPdu>(&bytes).unwrap()
        else {
            panic!("expected the capabilities advertisement");
        };
        advertise.0.iter().map(|set| set.version).collect()
    }

    #[test]
    fn without_h264_only_the_codecs_without_avc_are_offered() {
        let options = GraphicsPipelineOptions { enabled: true, h264: false };
        assert_eq!(advertised(&options), [CapabilityVersion::V8]);
    }

    /// Every set from V10.7 down, AVC444 and AVC420 included, where Media Foundation decodes
    /// H.264. A Windows without it (an N edition lacking the Media Feature Pack) and the other
    /// systems keep the sets without AVC.
    #[test]
    fn with_h264_avc_is_offered_where_this_system_decodes_it() {
        let options = GraphicsPipelineOptions { enabled: true, h264: true };
        #[cfg(windows)]
        let decodes = ironrdp_egfx_native::MediaFoundationH264Decoder::new(
            ironrdp_egfx_native::YuvMatrix::Bt709Full,
        )
        .is_ok();
        #[cfg(not(windows))]
        let decodes = false;
        let expected: &[CapabilityVersion] = if decodes {
            &[
                CapabilityVersion::V10_7,
                CapabilityVersion::V10_6,
                CapabilityVersion::V10_5,
                CapabilityVersion::V10_4,
                CapabilityVersion::V10_3,
                CapabilityVersion::V10_2,
                CapabilityVersion::V10_1,
                CapabilityVersion::V10,
                CapabilityVersion::V8_1,
                CapabilityVersion::V8,
            ]
        } else {
            &[CapabilityVersion::V8]
        };
        assert_eq!(advertised(&options), expected);
    }
}
