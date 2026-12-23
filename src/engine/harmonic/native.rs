//! Network sources need only the two edge windows. A local file can
//! also supply a tempo check when neither edge has a steady pulse.
use super::{
    Profile, measure,
    samples::{Mono, WINDOW},
};
use std::{io::Seek, sync::LazyLock};
use symphonia::core::{
    codecs::registry::CodecRegistry,
    common::Tier,
    formats::{SeekMode, SeekTo, TrackType, probe::Hint, well_known::FORMAT_ID_MKV},
    io::{MediaSource, MediaSourceStream},
    units::Time,
};

static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    registry
});

pub(super) fn analyze(input: impl MediaSource + 'static, expected: f64) -> Option<Profile> {
    let (duration, read) = windows(input, expected)?;
    edges(duration, read)
}

pub(super) fn analyze_local(input: std::fs::File, expected: f64) -> Option<Profile> {
    // Some MP4 readers cannot resume after the EOF check. Let the
    // first reader drop before rewinding its shared file position.
    let second = input.try_clone().ok();
    let (duration, read) = windows(input, expected)?;
    let mut profile = edges(duration, read)?;
    if profile.needs_body(duration)
        && let Some(mut file) = second
        && file.rewind().is_ok()
        && let Some((_, mut read)) = windows(file, duration)
        && let Some(part) = read(24., WINDOW)
        && part.len() == WINDOW
    {
        profile.check_body(&super::analysis::Body::new(&part));
    }
    Some(profile)
}

type WindowReader = Box<dyn FnMut(f64, usize) -> Option<Vec<u8>>>;

fn windows(input: impl MediaSource + 'static, expected: f64) -> Option<(f64, WindowReader)> {
    let stream = MediaSourceStream::new(Box::new(input), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&Hint::new(), stream, Default::default(), Default::default())
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let id = track.id;
    let base = track.time_base?;
    let duration = track
        .duration
        .and_then(|d| base.calc_duration(d))
        .map(|t| t.as_secs_f64())
        .filter(|d| *d > 0.)
        .unwrap_or(expected);
    if !(0.1..=86400.).contains(&duration) || (expected > 0. && (duration - expected).abs() > 1.) {
        return None;
    }
    let mut decoder = CODECS
        .make_audio_decoder(track.codec_params.as_ref()?.audio()?, &Default::default())
        .ok()?;
    // WebM cues may point at the following cluster. Start early and trim
    // according to packet timestamps instead of shifting the closing window.
    let preroll = if format.format_info().format == FORMAT_ID_MKV {
        6.
    } else {
        0.
    };
    let mut samples = Vec::<i16>::new();
    let window = move |offset: f64, limit: usize| {
        if offset > 0. {
            format
                .seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time: Time::from_millis(((offset - preroll) * 1000.).round() as i64),
                        track_id: Some(id),
                    },
                )
                .ok()?;
            decoder.reset();
        }
        let mut mono = None;
        let mut pcm = Vec::with_capacity(limit);
        let mut rate = 0;
        // Bound work even for streams with non-advancing timestamps.
        for _ in 0..12000 {
            let Some(packet) = format.next_packet().ok()? else {
                return Some(pcm);
            };
            if packet.track_id != id {
                continue;
            }
            let buf = decoder.decode(&packet).ok()?;
            let spec = buf.spec();
            let channels = spec.channels().count();
            if !(1..=8).contains(&channels)
                || !(8000..=192000).contains(&spec.rate())
                || (rate != 0 && rate != spec.rate())
                || buf.samples_interleaved() > 1_536_000
            {
                return None;
            }
            rate = spec.rate();
            let down = mono.get_or_insert_with(|| Mono::new(rate));
            let skip = if offset > 0. && pcm.is_empty() {
                let delta = offset - base.calc_time(packet.pts)?.as_secs_f64();
                if !(-0.15..=10.).contains(&delta) {
                    return None;
                }
                (delta * f64::from(rate)).round() as usize
            } else {
                0
            };
            samples.resize(buf.samples_interleaved(), 0);
            buf.copy_to_slice_interleaved(&mut samples);
            for frame in samples.chunks_exact(channels).skip(skip) {
                let sample = match *frame {
                    [a] => i32::from(a),
                    [a, b] => (i32::from(a) + i32::from(b)) / 2,
                    _ => frame.iter().map(|&v| i32::from(v)).sum::<i32>() / channels as i32,
                };
                if let Some(value) = down.push(sample) {
                    pcm.extend_from_slice(&value.to_le_bytes());
                    if pcm.len() >= limit {
                        return Some(pcm);
                    }
                }
            }
        }
        None
    };
    Some((duration, Box::new(window)))
}

fn edges(duration: f64, mut window: WindowReader) -> Option<Profile> {
    let short = duration <= 48.;
    let head = window(0., if short { 2 * WINDOW } else { WINDOW })?;
    if short {
        if (head.len() as f64 / 16000. - duration).abs() > 0.25 {
            return None;
        }
        Some(measure(&head, None, true))
    } else {
        if head.len() != WINDOW {
            return None;
        }
        // A byte-based MP3 seek can miss on VBR material. Confirm that
        // the stream really ends near the predicted final frame.
        let tail = window(duration - 24., WINDOW + 4000)?;
        if tail.len().abs_diff(WINDOW) >= 4000 {
            return None;
        }
        Some(measure(
            &head,
            Some(&tail[tail.len().saturating_sub(WINDOW)..]),
            false,
        ))
    }
}
