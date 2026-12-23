//! Reduce decoded music to the same 8 kHz mono windows as the FFmpeg path.
//! No work happens inside the hardware callback and no microphone samples enter here.
use super::analysis::Body;

const RATE: usize = 8000;
pub(super) const WINDOW: usize = 24 * RATE * 2;

pub(super) struct Mono {
    rate: u32,
    phase: u32,
    sum: i64,
}

impl Mono {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            rate,
            phase: 0,
            sum: 0,
        }
    }

    // Integrate over each output frame, including fractional input samples
    // at 44.1 kHz. Keep phase across packet and pipe boundaries.
    pub(super) fn push(&mut self, sample: i32) -> Option<i16> {
        let step = RATE as u32;
        let need = self.rate - self.phase;
        if need > step {
            self.sum += i64::from(sample) * i64::from(step);
            self.phase += step;
            return None;
        }
        let value = (self.sum + i64::from(sample) * i64::from(need)) / i64::from(self.rate);
        self.phase = step - need;
        self.sum = i64::from(sample) * i64::from(self.phase);
        Some(value as i16)
    }
}

pub(in crate::engine) struct Capture {
    mono: Mono,
    fragment: [u8; 4],
    used: usize,
    head: Vec<u8>,
    tail: Vec<u8>,
    body: Option<Body>,
    written: usize,
}

impl Capture {
    pub(super) fn new() -> Self {
        Self {
            mono: Mono::new(44100),
            fragment: [0; 4],
            used: 0,
            head: Vec::new(),
            tail: Vec::new(),
            body: None,
            written: 0,
        }
    }

    fn frame(&mut self, [a, b, c, d]: [u8; 4]) {
        let sample =
            (i32::from(i16::from_le_bytes([a, b])) + i32::from(i16::from_le_bytes([c, d]))) / 2;
        if let Some(value) = self.mono.push(sample) {
            let bytes = value.to_le_bytes();
            if self.written < WINDOW {
                self.head.extend_from_slice(&bytes);
            } else if self.tail.len() < WINDOW {
                self.tail.extend_from_slice(&bytes);
            } else {
                if self.written == 2 * WINDOW {
                    self.body = Some(Body::new(&self.tail));
                }
                let i = self.written % WINDOW;
                self.tail[i..i + 2].copy_from_slice(&bytes);
            }
            self.written += 2;
        }
    }

    pub(in crate::engine) fn feed(&mut self, mut bytes: &[u8]) {
        if self.used > 0 {
            let n = (4 - self.used).min(bytes.len());
            self.fragment[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.used += n;
            if self.used < 4 {
                return;
            }
            self.frame(self.fragment);
            self.used = 0;
            bytes = &bytes[n..];
        }
        let (frames, rest) = bytes.as_chunks::<4>();
        for &frame in frames {
            self.frame(frame);
        }
        self.fragment[..rest.len()].copy_from_slice(rest);
        self.used = rest.len();
    }

    pub(super) fn complete(&self, seconds: f64) -> bool {
        self.used == 0 && seconds > 0. && (self.written as f64 / 16000. - seconds).abs() <= 1.
    }

    pub(super) fn profile(mut self, seconds: f64) -> super::Profile {
        let body = self.body.take();
        let (head, tail) = self.windows();
        let mut profile = super::measure(&head, tail.as_deref(), tail.is_none());
        if profile.needs_body(seconds)
            && let Some(body) = body
        {
            profile.check_body(&body);
        }
        profile
    }

    pub(super) fn windows(mut self) -> (Vec<u8>, Option<Vec<u8>>) {
        if self.written <= 2 * WINDOW {
            self.head.extend_from_slice(&self.tail);
            (self.head, None)
        } else {
            self.tail.rotate_left(self.written % WINDOW);
            (self.head, Some(self.tail))
        }
    }
}
