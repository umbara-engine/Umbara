//! Audio clips as their import settings make them: decoded (WAV, OGG Vorbis, MP3, FLAC, AIFF,
//! M4A), mixed down to mono if asked, and encoded again as Ogg Vorbis (or WAV, for mono clips
//! kept uncompressed). The audio engine plays what comes out, in the editor as in builds.

use serde::{Deserialize, Serialize};

/// How an audio clip is imported, kept in its `.meta`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioImport {
    pub compression: AudioCompression,
    /// Vorbis quality, 0 (smallest) to 1 (best).
    pub quality: f32,
    /// Both channels mixed into one: half the size, and what positional (3D) sounds want.
    pub mono: bool,
}

impl Default for AudioImport {
    fn default() -> Self {
        AudioImport {
            compression: AudioCompression::Keep,
            quality: 0.5,
            mono: false,
        }
    }
}

impl AudioImport {
    /// Whether the clip plays as its file is.
    pub fn keeps_file(&self) -> bool {
        self.compression == AudioCompression::Keep && !self.mono
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCompression {
    /// The file as it is (mono ones become a 16-bit WAV).
    #[default]
    Keep,
    /// Ogg Vorbis: a tenth of a WAV's size, or less.
    Vorbis,
}

/// Decoded audio: interleaved samples, -1 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Pcm {
    pub sample_rate: u32,
    pub channels: usize,
    pub samples: Vec<f32>,
}

impl Pcm {
    /// How many frames (a sample per channel) it has.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }

    /// Its channels averaged into one.
    pub fn to_mono(&self) -> Pcm {
        let c = self.channels.max(1);
        Pcm {
            sample_rate: self.sample_rate,
            channels: 1,
            samples: self
                .samples
                .chunks(c)
                .map(|f| f.iter().sum::<f32>() / c as f32)
                .collect(),
        }
    }
}

/// An audio file decoded (as much of it as reads: see [`decode_with_warnings`]).
pub fn decode(bytes: &[u8]) -> Result<Pcm, String> {
    decode_with_warnings(bytes).map(|(pcm, _)| pcm)
}

/// An audio file decoded, and what was wrong with it: a damaged stretch is left out (the rest
/// kept), a file cut short keeps what came before. Only a file with nothing to hear fails.
pub fn decode_with_warnings(bytes: &[u8]) -> Result<(Pcm, Vec<String>), String> {
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::TrackType;
    use symphonia::core::io::MediaSourceStream;
    let mss = MediaSourceStream::new(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        Default::default(),
    );
    let mut reader = symphonia::default::get_probe()
        .probe(
            &Default::default(),
            mss,
            Default::default(),
            Default::default(),
        )
        .map_err(|e| format!("not a sound file we read ({e})"))?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or("no audio in the file")?;
    let id = track.id;
    let Some(CodecParameters::Audio(params)) = track.codec_params.as_ref() else {
        return Err("no audio in the file".to_owned());
    };
    let sample_rate = params.sample_rate.ok_or("the sample rate isn't known")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &Default::default())
        .map_err(|e| e.to_string())?;
    let mut samples = Vec::new();
    let mut channels = 0;
    let mut packet_samples: Vec<f32> = Vec::new();
    let mut warnings = Vec::new();
    // Damaged packets left out, and the first reason.
    let mut skipped: (usize, Option<String>) = (0, None);
    loop {
        match reader.next_packet() {
            Ok(Some(packet)) => {
                if packet.track_id != id {
                    continue;
                }
                let buffer = match decoder.decode(&packet) {
                    Ok(b) => b,
                    Err(e @ Error::DecodeError(_)) => {
                        skipped.0 += 1;
                        skipped.1.get_or_insert_with(|| e.to_string());
                        continue;
                    }
                    Err(e) => return Err(e.to_string()),
                };
                // A packet laid out unlike the rest isn't mixed in.
                let n = buffer.num_planes().max(1);
                if channels != 0 && n != channels {
                    skipped.0 += 1;
                    continue;
                }
                channels = n;
                packet_samples.clear();
                buffer.copy_to_vec_interleaved(&mut packet_samples);
                samples.extend_from_slice(&packet_samples);
            }
            Ok(None) => break,
            // Cut short, or damaged past reading on: what came before is kept.
            Err(e) if !samples.is_empty() => {
                warnings.push(format!(
                    "the sound stops at {:.2} s, where its file can't be read on ({e})",
                    samples.len() as f32 / channels.max(1) as f32 / sample_rate as f32
                ));
                break;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    if let (n @ 1.., why) = skipped {
        if samples.is_empty() {
            return Err(why.unwrap_or_else(|| "nothing in it could be decoded".to_owned()));
        }
        warnings.push(format!(
            "{n} damaged stretch{} left out ({})",
            if n == 1 { "" } else { "es" },
            why.unwrap_or_else(|| "channels that change".to_owned())
        ));
    }
    Ok((
        Pcm {
            sample_rate,
            channels: channels.max(1),
            samples,
        },
        warnings,
    ))
}

/// Without the importers (in the browser) there's no Vorbis encoder.
#[cfg(not(feature = "import"))]
pub fn encode_vorbis(_: &Pcm, _: f32) -> Result<Vec<u8>, String> {
    Err("Vorbis is only encoded where the importers are built".to_owned())
}

/// `pcm` as Ogg Vorbis at `quality` (0 to 1). The stream's serial is fixed: the same sound
/// gives the same bytes.
#[cfg(feature = "import")]
pub fn encode_vorbis(pcm: &Pcm, quality: f32) -> Result<Vec<u8>, String> {
    use std::num::{NonZeroU8, NonZeroU32};
    let rate = NonZeroU32::new(pcm.sample_rate).ok_or("no sample rate")?;
    let channels = NonZeroU8::new(pcm.channels.clamp(1, 8) as u8).ok_or("no channels")?;
    let mut builder =
        vorbis_rs::VorbisEncoderBuilder::new_with_serial(rate, channels, Vec::new(), 0x756d_6261);
    builder.bitrate_management_strategy(vorbis_rs::VorbisBitrateManagementStrategy::QualityVbr {
        target_quality: quality.clamp(0.0, 1.0),
    });
    let mut encoder = builder.build().map_err(|e| e.to_string())?;
    let c = usize::from(channels.get());
    let mut planes: Vec<Vec<f32>> = vec![Vec::with_capacity(1024); c];
    for block in pcm.samples.chunks(1024 * c) {
        for p in &mut planes {
            p.clear();
        }
        for frame in block.chunks(c) {
            for (p, s) in planes.iter_mut().zip(frame) {
                p.push(*s);
            }
        }
        encoder
            .encode_audio_block(&planes)
            .map_err(|e| e.to_string())?;
    }
    encoder.finish().map_err(|e| e.to_string())
}

/// `pcm` as a 16-bit WAV.
pub fn encode_wav(pcm: &Pcm) -> Vec<u8> {
    let channels = pcm.channels.max(1) as u16;
    let data_len = (pcm.samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&pcm.sample_rate.to_le_bytes());
    out.extend_from_slice(&(pcm.sample_rate * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in &pcm.samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// An audio file as `settings` make it (the file itself when they keep it).
pub fn apply(bytes: &[u8], settings: &AudioImport) -> Result<Vec<u8>, String> {
    if settings.keeps_file() {
        return Ok(bytes.to_vec());
    }
    let mut pcm = decode(bytes)?;
    if settings.mono && pcm.channels > 1 {
        pcm = pcm.to_mono();
    }
    match settings.compression {
        AudioCompression::Vorbis => encode_vorbis(&pcm, settings.quality),
        AudioCompression::Keep => Ok(encode_wav(&pcm)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a stereo tone: 440 Hz on the left, 660 on the right.
    fn tone() -> Pcm {
        let rate = 44_100;
        let mut samples = Vec::new();
        for i in 0..rate {
            let t = i as f32 / rate as f32;
            samples.push((t * 440.0 * std::f32::consts::TAU).sin() * 0.5);
            samples.push((t * 660.0 * std::f32::consts::TAU).sin() * 0.5);
        }
        Pcm {
            sample_rate: rate,
            channels: 2,
            samples,
        }
    }

    #[test]
    fn clips_become_vorbis_and_mono() {
        let wav = encode_wav(&tone());
        let back = decode(&wav);
        assert!(
            back.as_ref()
                .is_ok_and(|p| p.channels == 2 && p.frames() == 44_100)
        );
        // Kept: the file as it is.
        assert_eq!(apply(&wav, &AudioImport::default()), Ok(wav.clone()));
        // Vorbis: far smaller, the same length and rate.
        let ogg = apply(
            &wav,
            &AudioImport {
                compression: AudioCompression::Vorbis,
                ..Default::default()
            },
        );
        let Ok(ogg) = ogg else {
            unreachable!("{:?}", ogg.err())
        };
        assert!(ogg.starts_with(b"OggS"));
        assert!(ogg.len() * 8 < wav.len(), "{} vs {}", ogg.len(), wav.len());
        let Ok(p) = decode(&ogg) else {
            unreachable!("decodes")
        };
        assert_eq!((p.sample_rate, p.channels), (44_100, 2));
        assert!(p.frames().abs_diff(44_100) < 2048, "{}", p.frames());
        // Mono, kept uncompressed: a WAV with one channel, the two mixed.
        let mono = apply(
            &wav,
            &AudioImport {
                mono: true,
                ..Default::default()
            },
        );
        let Ok(m) = mono.and_then(|b| decode(&b)) else {
            unreachable!("mono decodes")
        };
        assert_eq!((m.channels, m.frames()), (1, 44_100));
        let t = tone();
        let mixed = (t.samples[200] + t.samples[201]) / 2.0;
        assert!((m.samples[100] - mixed).abs() < 1e-3);
        // Mono Vorbis.
        let both = apply(
            &wav,
            &AudioImport {
                compression: AudioCompression::Vorbis,
                mono: true,
                quality: 0.2,
            },
        );
        assert!(both.and_then(|b| decode(&b)).is_ok_and(|p| p.channels == 1));
    }

    /// A clip cut short part way (a copy that stopped) keeps what came before, and says
    /// where it stops; one with nothing to hear is still an error.
    #[test]
    fn clips_cut_short_keep_what_reads() {
        let wav = encode_wav(&tone());
        // Three fifths of it, and half a sample.
        let cut = &wav[..44 + (wav.len() - 44) * 3 / 5 + 1];
        let got = decode_with_warnings(cut);
        let Ok((pcm, warnings)) = got else {
            unreachable!("{:?}", got.err())
        };
        assert_eq!(pcm.channels, 2);
        assert!(
            pcm.frames().abs_diff(44_100 * 3 / 5) < 2_048,
            "{}",
            pcm.frames()
        );
        assert!(
            warnings.len() == 1 && warnings[0].contains("stops at 0.6"),
            "{warnings:?}"
        );
        assert!(decode(&wav[..30]).is_err());
    }
}
