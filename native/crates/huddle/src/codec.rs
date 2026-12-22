//! The video codec, behind two traits, so that another one can replace it.

use openh264::{
    OpenH264API,
    decoder::DecoderConfig,
    encoder::{
        BitRate, Complexity, EncoderConfig, FrameRate, FrameType, RateControlMode, SpsPpsStrategy,
        UsageType, VuiConfig,
    },
    formats::YUVSource,
};

use crate::picture::{Frame, Planes};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub trait Decoder {
    /// Decodes one frame and shows its picture, unless the codec needs more data first.
    fn decode(&mut self, data: &[u8], show: &mut dyn FnMut(Planes<'_>)) -> Result<(), Error>;
}

/// What a stream needs from its encoder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Goal {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub bits: u32,
    /// Sharp text matters more than motion.
    pub screen: bool,
}

pub trait Encoder {
    /// Encodes a picture into `out`, and tells whether it is whole, so that a decoder can start
    /// with it. An empty `out` means that the encoder left the picture out to save bits.
    fn encode(&mut self, frame: &Frame, whole: bool, out: &mut Vec<u8>) -> Result<bool, Error>;
}

pub fn decoder() -> Result<Box<dyn Decoder>, Error> {
    let api = OpenH264API::from_source();
    let decoder = openh264::decoder::Decoder::with_api_config(api, DecoderConfig::new())?;
    Ok(Box::new(OpenH264Decoder(decoder)))
}

pub fn encoder(goal: Goal) -> Result<Box<dyn Encoder>, Error> {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(goal.bits))
        .max_frame_rate(FrameRate::from_hz(goal.fps as f32))
        .rate_control_mode(RateControlMode::Bitrate)
        .usage_type(if goal.screen {
            UsageType::ScreenContentRealTime
        } else {
            UsageType::CameraVideoRealTime
        })
        .complexity(Complexity::Low)
        .sps_pps_strategy(SpsPpsStrategy::ConstantId)
        .num_threads(1)
        // Whole pictures come when somebody asks. One at each cut would only cost bits.
        .scene_change_detect(false)
        .vui(VuiConfig::bt601());
    let encoder = openh264::encoder::Encoder::with_api_config(OpenH264API::from_source(), config)?;
    Ok(Box::new(OpenH264Encoder(encoder)))
}

struct OpenH264Decoder(openh264::decoder::Decoder);

impl Decoder for OpenH264Decoder {
    fn decode(&mut self, data: &[u8], show: &mut dyn FnMut(Planes<'_>)) -> Result<(), Error> {
        if let Some(picture) = self.0.decode(data)? {
            let (width, height) = picture.dimensions();
            let (bright, colour, _) = picture.strides();
            show(Planes {
                width,
                height,
                data: [picture.y(), picture.u(), picture.v()],
                strides: [bright, colour],
            });
        }
        Ok(())
    }
}

struct OpenH264Encoder(openh264::encoder::Encoder);

impl Encoder for OpenH264Encoder {
    fn encode(&mut self, frame: &Frame, whole: bool, out: &mut Vec<u8>) -> Result<bool, Error> {
        if whole {
            self.0.force_intra_frame();
        }
        let stream = self.0.encode(frame)?;
        out.clear();
        stream.write_vec(out);
        Ok(matches!(stream.frame_type(), FrameType::IDR))
    }
}

impl YUVSource for Frame {
    fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn strides(&self) -> (usize, usize, usize) {
        (self.width, self.width / 2, self.width / 2)
    }

    fn y(&self) -> &[u8] {
        &self.data[0]
    }

    fn u(&self) -> &[u8] {
        &self.data[1]
    }

    fn v(&self) -> &[u8] {
        &self.data[2]
    }
}
