//! Makes a recording from an audio file of the user.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::packet::Packet;

use crate::audio::{self, FRAME, RATE, Rate};
use crate::clip::{Clip, loudness};
use crate::mp4::{self, STEP};

const NO_SOUND: &str = "Taut Native cannot read this file as audio";

/// The one format that the library finds in a file, but does not decode.
struct Opus {
    decoder: opus::Decoder,
    out: Vec<f32>,
}

enum Reader {
    Opus(Opus),
    Other(Box<dyn AudioDecoder>, Vec<f32>),
}

impl Reader {
    /// The rate, the number of channels and the mixed samples of a packet. A damaged packet has none.
    fn read(&mut self, packet: &Packet) -> Result<(u32, usize, &[f32]), Error> {
        match self {
            Self::Opus(Opus { decoder, out }) => {
                let count = decoder.decode_float(&packet.data, out, false);
                Ok((RATE, 1, &out[..count.unwrap_or(0)]))
            }
            Self::Other(decoder, out) => match decoder.decode(packet) {
                Ok(sound) => {
                    let spec = sound.spec();
                    let (rate, channels) = (spec.rate(), spec.channels().count());
                    sound.copy_to_vec_interleaved(out);
                    Ok((rate, channels, out))
                }
                Err(Error::DecodeError(_) | Error::IoError(_)) => Ok((RATE, 1, &[])),
                Err(error) => Err(error),
            },
        }
    }
}

/// Reads an audio file, or the sound of a video, that has at most `limit` seconds. The error is for
/// the user.
pub fn read(path: &Path, limit: u32) -> Result<Clip, String> {
    let file = File::open(path).map_err(|error| format!("The file does not open: {error}"))?;
    let samples = decode(file, path, limit)?;
    if samples.is_empty() {
        return Err(NO_SOUND.to_owned());
    }
    let mut encoder = audio::encoder().map_err(|error| error.to_string())?;
    let (mut sound, mut levels) = (Vec::new(), Vec::new());
    for part in samples.chunks(FRAME) {
        let mut frame = part.to_vec();
        frame.resize(FRAME, 0.0);
        let packed = audio::pack(&mut encoder, &frame);
        let (data, level) = packed.map_err(|error| error.to_string())?;
        sound.push(data);
        levels.push(loudness(level));
    }
    Ok(Clip {
        file: mp4::write(&sound, &mp4::Film::default()),
        length: STEP * sound.len() as u32,
        levels,
    })
}

/// The sound at 48 kHz, with all channels in one.
fn decode(file: File, path: &Path, limit: u32) -> Result<Vec<f32>, String> {
    let bad = |_| NO_SOUND.to_owned();
    let mut hint = Hint::new();
    if let Some(end) = path.extension().and_then(|end| end.to_str()) {
        hint.with_extension(end);
    }
    let file = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&hint, file, Default::default(), Default::default())
        .map_err(bad)?;
    let track = format.default_track(TrackType::Audio).ok_or(NO_SOUND)?;
    let track_id = track.id;
    let about = track.codec_params.as_ref().and_then(|about| about.audio());
    let about = about.ok_or(NO_SOUND)?;
    let mut reader = if about.codec == CODEC_ID_OPUS {
        let decoder = opus::Decoder::new(RATE, opus::Channels::Mono);
        Reader::Opus(Opus {
            decoder: decoder.map_err(|error| error.to_string())?,
            // A packet has at most 120 ms.
            out: vec![0.0; 6 * FRAME],
        })
    } else {
        let codecs = symphonia::default::get_codecs();
        let decoder = codecs.make_audio_decoder(about, &AudioDecoderOptions::default());
        Reader::Other(decoder.map_err(bad)?, Vec::new())
    };
    let mut samples = Vec::new();
    let mut converter: Option<(u32, Rate)> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // A file that somebody cut still has a start.
            Err(_) if !samples.is_empty() => break,
            Err(error) => return Err(bad(error)),
        };
        if packet.track_id != track_id {
            continue;
        }
        let (rate, channels, sound) = reader.read(&packet).map_err(bad)?;
        let mono: Vec<f32> = sound
            .chunks_exact(channels.max(1))
            .map(|all| all.iter().sum::<f32>() / all.len() as f32)
            .collect();
        if converter.as_ref().is_none_or(|(from, _)| *from != rate) && !mono.is_empty() {
            converter = Some((rate, Rate::new(rate, RATE)));
        }
        if let Some((_, converter)) = &mut converter {
            converter.convert(&mono, |sample| samples.push(sample));
        }
        if samples.len() > (limit * RATE) as usize {
            return Err(format!("The audio can have at most {limit} seconds"));
        }
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    /// A stereo WAV file at 44.1 kHz, with a tone only on the left.
    fn wav(seconds: f32) -> Vec<u8> {
        let count = (44_100.0 * seconds) as u32;
        let sound = (0..count).flat_map(|at| {
            let left = (at as f32 / 44_100.0 * 440.0 * TAU).sin() * 16_000.0;
            [left as i16, 0]
        });
        let sound: Vec<u8> = sound.flat_map(i16::to_le_bytes).collect();
        let size = sound.len() as u32;
        let mut out = b"RIFF".to_vec();
        out.extend((36 + size).to_le_bytes());
        out.extend(b"WAVEfmt ");
        for word in [16, 0x0002_0001, 44_100, 44_100 * 4, 0x0010_0004] {
            out.extend(u32::to_le_bytes(word));
        }
        out.extend(b"data");
        out.extend(size.to_le_bytes());
        out.extend(sound);
        out
    }

    #[test]
    fn a_file_becomes_a_recording_that_can_be_read_again() {
        let folder = std::env::temp_dir().join(format!("taut-listen-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, data: &[u8]| {
            let path = folder.join(name);
            std::fs::write(&path, data).unwrap();
            path
        };
        // The name does not say what it is.
        let clip = read(&file("tone", &wav(1.5)), 10).unwrap();
        assert_eq!(clip.length.as_millis(), 1500);
        // Half of the tone, so -15 dB.
        let level = clip.levels[clip.levels.len() / 2];
        assert!((0.84..0.89).contains(&level), "{level}");

        // Taut's own recordings have Opus.
        let again = read(&file("name.m4a", &clip.file), 10).unwrap();
        assert!(again.length.abs_diff(clip.length) <= STEP, "{again:?}");
        let loud = again.levels[again.levels.len() / 2];
        assert!((loud - level).abs() < 0.05, "{loud}");

        let long = read(&file("long.wav", &wav(2.5)), 2).unwrap_err();
        assert_eq!(long, "The audio can have at most 2 seconds");
        assert_eq!(read(&file("text.mp3", b"hello"), 2).unwrap_err(), NO_SOUND);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
