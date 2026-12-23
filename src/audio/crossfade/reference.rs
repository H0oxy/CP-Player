//! An imported transition is a candidate for this ordered pair only.
//! The recording, clocks, gain and filters are always local to Luma.
use super::{FRAME, Plan, RATE, dynamics, ending::Mode, strategy};
use crate::audio::normalize::Level;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Reference {
    a: f64,
    b: f64,
    duration_a: f64,
    duration_b: f64,
    overlap: f64,
    sync: bool,
    custom: bool,
    original_speed: bool,
}

impl Reference {
    pub(crate) fn pair(from: &Value, to: &Value) -> Option<Self> {
        let a = from.get("spotify_mix")?;
        let b = to.get("spotify_mix")?;
        let t = a.get("next")?;
        if a["slot"].as_u64()?.checked_add(1)? != b["slot"].as_u64()?
            || t["to"].as_str()? != b["id"].as_str()?
        {
            return None;
        }
        let seconds = |v: &Value| {
            v.as_u64()
                .and_then(|ms| u32::try_from(ms).ok())
                .map(|ms| f64::from(ms) / 1000.)
        };
        Some(Self {
            a: seconds(&t["a"])?,
            b: seconds(&t["b"])?,
            duration_a: seconds(&a["ms"])?,
            duration_b: seconds(&b["ms"])?,
            overlap: seconds(&t["overlap"])?,
            sync: t["sync"].as_bool()?,
            custom: t["custom"].as_bool()?,
            original_speed: t["speed_a"].as_f64()? == 1. && t["speed_b"].as_f64()? == 1.,
        })
    }

    pub(crate) fn head(self) -> f64 {
        (self.b + self.overlap.min(f64::from(super::MAX_SECONDS)) + 1.).min(super::TAIL_SECONDS)
    }

    pub(crate) fn reserve(self) -> f64 {
        (self.duration_a - self.a + 5.).clamp(super::TAIL_SECONDS, 42.)
    }

    pub(super) fn candidate(
        self,
        tail: &[u8],
        head: &[u8],
        max: usize,
        incoming: f64,
        levels: &(Option<Level>, Option<Level>),
    ) -> Option<Plan> {
        // Preserve the exit relative to EOF even after a seek on A. The
        // incoming recording stays at normal speed and owns the new clock.
        let cut = self.duration_a - self.a - self.overlap;
        if !self.original_speed
            || !(0.5..=64.).contains(&self.overlap)
            || !(-0.15..=24.).contains(&cut)
            || self.b > 24.
            || (self.duration_b - incoming).abs() > 2.
            || self.a < 2.
            || self.b + self.overlap > self.duration_b + 0.15
        {
            return None;
        }
        let frames = |s: f64| (s * RATE as f64).round() as usize;
        let skip = frames(self.b);
        let trim = frames(cut.max(0.));
        let end = (tail.len() / FRAME).checked_sub(trim)?;
        let budget = max.min(frames(incoming - self.b) / 3);
        let mut span = frames(self.overlap);
        // Keep whole half-phrases for references longer than the device window.
        while span > budget && span >= RATE {
            span /= 2;
        }
        if span < RATE / 2
            || span > budget
            || end < span + RATE
            || head.len() / FRAME < skip + span + RATE / 5
        {
            return None;
        }
        let old = &tail[..end * FRAME];
        let new = &head[skip * FRAME..];
        let mut plan = Plan::analyze(old, new, span, Mode::Smart)?;
        let close = |p: &Plan| {
            p.trailing <= RATE / 3
                && p.leading <= RATE / 3
                && p.target().abs_diff(span) <= RATE / 2
                && p.frames.abs_diff(span) <= RATE / 2
        };
        // Match against the uncut context when a short excerpt on
        // its own has too few hits to establish either grid.
        let aligned = if self.sync && !self.custom && plan.info.get("vocal_after").is_none() {
            super::analysis::pickup::aligned_reference(tail, head, span, trim, skip, max)
        } else {
            None
        };
        if let Some(other) = aligned {
            plan = other;
        } else {
            if !close(&plan) {
                // Keep a detected vocal entrance and verified drum lock safe.
                if plan.info.get("vocal_after").is_some() || plan.info["matched"] == true {
                    return None;
                }
                // A second pass over an already trimmed window can treat
                // audible backing as another fade. Keep only the silence gate.
                plan = Plan::analyze(old, new, span, Mode::Fixed)?;
                if plan.leading > RATE
                    || plan.trailing > 2 * RATE
                    || plan.frames.abs_diff(span) > RATE / 5
                {
                    return None;
                }
            }
            plan.trailing += trim;
            plan.leading += skip;
            plan.info["intro"] = plan.offset().into();
            plan.info["outro"] = (plan.trailing as f64 / RATE as f64).into();
        }
        if plan.leading + 3 * plan.frames > frames(incoming)
            || plan.target() + RATE / 2 > tail.len() / FRAME
        {
            return None;
        }
        strategy::arrange(&mut plan, tail, head);
        dynamics::adapt(&mut plan, tail, head, levels.0.clone(), levels.1.clone());
        Some(plan)
    }

    pub(super) fn select(
        self,
        base: &mut Plan,
        candidate: Option<Plan>,
        tail: &[u8],
        head: &[u8],
        levels: &(Option<Level>, Option<Level>),
    ) {
        let mut source = "fallback";
        if let Some(mut other) = candidate
            && strategy::prefer_reference(
                base,
                &mut other,
                tail,
                head,
                levels,
                self.custom,
                self.sync,
            )
        {
            *base = other;
            source = if self.custom { "custom" } else { "auto" };
        }
        base.info["mix_reference"] = source.into();
    }

    pub(crate) fn compatible(self, recorded: f64) -> bool {
        recorded > 0. && (self.duration_a - recorded).abs() <= 2.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::crossfade::{CueHints, render_preview};
    fn hints() -> CueHints {
        CueHints {
            reference: Some(Reference {
                a: 23.,
                b: 3.2,
                duration_a: 30.,
                duration_b: 30.,
                overlap: 4.,
                sync: false,
                custom: true,
                original_speed: true,
            }),
            incoming_seconds: 30.,
            ..Default::default()
        }
    }

    #[test]
    fn manual_timing_moves_both_clocks_in_preview_and_on_the_device() {
        let tone = |hz: f32| {
            (0..30 * RATE)
                .flat_map(|i| {
                    let phase = std::f64::consts::TAU * f64::from(hz) * i as f64 / RATE as f64;
                    let sample = (phase.sin() * 6000.) as i16;
                    [sample.to_le_bytes(), sample.to_le_bytes()].concat()
                })
                .collect::<Vec<_>>()
        };
        let left = tone(440.);
        let right = tone(660.);
        assert!(
            hints()
                .reference
                .unwrap()
                .candidate(&left, &right, 12 * RATE, 30., &(None, None))
                .is_some()
        );
        let preview = render_preview(&left, &right, 30., hints(), [None, None]).unwrap();
        let live = Plan::prepare(
            &left,
            &right,
            12 * RATE,
            30 * RATE,
            true,
            hints(),
            (None, None),
        )
        .unwrap();
        assert_eq!(
            preview.info["mix_reference"], "custom",
            "frames={} style={} intro={} matched={}",
            preview.frames, preview.info["style"], preview.leading, preview.info["matched"]
        );
        assert_eq!(preview.info["join"], 23.);
        assert_eq!(preview.info["intro"], 3.2);
        assert_eq!(preview.info["seconds"], 4.);
        assert_eq!(live.target(), 7 * RATE);
        assert_eq!(live.leading, preview.leading);
        let plain = Plan::prepare(
            &left,
            &right,
            4 * RATE,
            30 * RATE,
            false,
            hints(),
            (None, None),
        )
        .unwrap();
        assert_eq!(plain.leading, 0);
        assert!(plain.info.get("mix_reference").is_none());
    }

    #[test]
    fn a_different_release_or_short_buffer_cannot_force_a_cut() {
        let audio = [6000i16.to_le_bytes(), (-6000i16).to_le_bytes()]
            .concat()
            .repeat(18 * RATE);
        let reference = hints().reference.unwrap();
        assert!(!reference.compatible(25.));
        assert!(
            reference
                .candidate(&audio, &audio, 12 * RATE, 35., &(None, None))
                .is_none()
        );
        assert!(
            reference
                .candidate(
                    &audio,
                    &audio[..4 * RATE * FRAME],
                    12 * RATE,
                    30.,
                    &(None, None)
                )
                .is_none()
        );
        let shifted = Reference {
            original_speed: false,
            ..reference
        };
        assert!(
            shifted
                .candidate(&audio, &audio, 12 * RATE, 30., &(None, None))
                .is_none()
        );
    }
}
