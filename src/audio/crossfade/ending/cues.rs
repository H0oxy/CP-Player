//! Playlist marks describe quiet edges measured on mono audio. A mark
//! alone never authorizes removing samples from either stereo channel.
use super::{FRAME, HOP, rms, silence};

#[derive(Clone, Copy, Default)]
pub(crate) struct CueHints {
    pub intro: f64,
    pub outro: f64,
    pub incoming_seconds: f64,
    pub reference: Option<super::super::Reference>,
}

impl CueHints {
    pub(super) fn confirmed_intro(self, head: &[u8]) -> usize {
        if !(0.15..=24.).contains(&self.intro) {
            return 0;
        }
        let hops = (self.intro * 100.).round() as usize + 150;
        let levels: Vec<_> = head
            .as_chunks::<{ HOP * FRAME }>()
            .0
            .iter()
            .take(hops)
            .map(|b| rms(b))
            .collect();
        confirmed(&levels, self.intro, false)
    }

    // At EOF the outgoing buffer can be gone before a blend is ready.
    // Remove only verified lead-in from the standby, in whole PCM frames.
    pub(crate) fn fallback_bytes(self, head: &[u8], smart: bool) -> usize {
        let quiet = silence(
            head.as_chunks::<{ HOP * FRAME }>().0.iter().map(|b| rms(b)),
            if smart { 15 } else { 75 },
        );
        quiet.max(self.confirmed_intro(head)) * HOP * FRAME
    }
}

// Levels run inwards from either edge in 10 ms steps. Leave room for
// the 100 ms annotation resolution and differing decoder start times.
pub(super) fn confirmed(levels: &[f32], hint: f64, tail: bool) -> usize {
    if !(0.15..=24.).contains(&hint) {
        return 0;
    }
    let at = (hint * 100.).round() as usize;
    if levels.len() < at + 50 {
        return 0;
    }
    // Require at least half a second of support from the body. A lone
    // transient or an entirely silent window cannot confirm a cue.
    let mut body = levels[at..levels.len().min(at + 150)].to_vec();
    let supported = body.len() - 50;
    let reference = *body.select_nth_unstable_by(supported, f32::total_cmp).1;
    if reference < 180. {
        return 0;
    }
    // Preserve a quiet but active opening, a late return after a break,
    // and wide stereo that happened to cancel in the mono measurement.
    let gate = (0.10 * reference).clamp(18., 360.);
    let Some(edge) = levels.iter().position(|&v| v >= gate) else {
        return 0;
    };
    if edge.abs_diff(at) > 40 {
        return 0;
    }
    let cut = edge.saturating_sub(if tail { 16 } else { 4 });
    // Keep distinct attacks or releases even below the gate. Compare
    // each 10 ms block with 50 ms beside it, in either direction. This
    // also protects a single note without estimating a tempo in plain mode.
    let accent = |peak: f32, nearby: &[f32]| {
        peak >= 100. && peak > 2.5 * nearby.iter().sum::<f32>() / nearby.len() as f32
    };
    if levels[..cut]
        .windows(6)
        .any(|w| accent(w[0], &w[1..]) || accent(w[5], &w[..5]))
    {
        return 0;
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::crossfade::{
        RATE,
        ending::{Mode, plan},
    };

    fn block(value: i16, hops: usize) -> Vec<u8> {
        [value.to_le_bytes(), (-value).to_le_bytes()]
            .concat()
            .repeat(hops * HOP)
    }

    #[test]
    fn marked_low_level_padding_uses_stereo_boundaries_in_both_modes_and_at_eof() {
        let hints = CueHints {
            intro: 5.5,
            outro: 8.6,
            incoming_seconds: 30.,
            ..Default::default()
        };
        let body = block(8000, 1000);
        let tail = [body.clone(), block(300, 860)].concat();
        let head = [block(300, 550), body.clone()].concat();
        for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
            let mix = plan(&tail, &head, 5 * RATE, 90 * RATE, mode, hints).unwrap();
            assert_eq!(mix.leading, 546 * HOP);
            assert_eq!(mix.info["intro"], 5.46);
            assert_eq!(mix.trailing, 844 * HOP);
            assert_eq!(mix.frames, 5 * RATE);
            assert_eq!(
                hints.fallback_bytes(&head, !matches!(mode, Mode::Ordinary)),
                mix.leading * FRAME
            );
            let late = plan(&block(0, 600), &head, 5 * RATE, 90 * RATE, mode, hints).unwrap();
            assert_eq!(late.leading, mix.leading);
            assert_eq!(late.target(), 6 * RATE);
            let short = CueHints {
                incoming_seconds: 9.,
                ..hints
            };
            let mix = plan(
                &tail,
                &head[..9 * RATE * FRAME],
                3 * RATE,
                90 * RATE,
                mode,
                short,
            )
            .unwrap();
            assert!(mix.frames * 3 <= 9 * RATE - mix.leading);
        }
    }

    #[test]
    fn stale_mono_cues_cannot_erase_a_first_note_or_the_last_return() {
        let hints = CueHints {
            intro: 5.5,
            outro: 5.5,
            incoming_seconds: 30.,
            ..Default::default()
        };
        let mut edge = vec![300.; 550];
        edge.extend([8000.; 200]);
        for i in [0, 30, 180] {
            edge[i] = 9000.;
            for tail in [false, true] {
                assert_eq!(confirmed(&edge, 5.5, tail), 0);
            }
            edge[i] = 300.;
        }
        edge[..550].fill(40.);
        edge[0] = 310.;
        assert_eq!(confirmed(&edge, 5.5, false), 0);
        for i in (0..550).step_by(50) {
            edge[i] = 350.;
            edge[i + 1..i + 50].fill(50.);
        }
        assert_eq!(confirmed(&edge, 5.5, false), 0);
        assert_eq!(hints.fallback_bytes(&block(0, 570), true), 0);
        let active = block(4600, 900);
        for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
            let mix = plan(&active, &active, 5 * RATE, 90 * RATE, mode, hints).unwrap();
            assert_eq!((mix.leading, mix.trailing), (0, 0));
            assert_eq!(
                hints.fallback_bytes(&active, !matches!(mode, Mode::Ordinary)),
                0
            );
        }
    }
}
