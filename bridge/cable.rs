use super::*;

struct Sender {
    source: P,
    next: u64,
}
unsafe extern "C" fn name(_: P) -> S {
    c"CP Player Virtual Cable".as_ptr()
}
unsafe extern "C" fn create(_: P, source: P) -> P {
    Box::into_raw(Box::new(Sender { source, next: 0 })).cast()
}
unsafe extern "C" fn destroy(data: P) {
    drop(Box::from_raw(data.cast::<Sender>()))
}
unsafe extern "C" fn tick(data: P, _: f32) {
    let s = &mut *data.cast::<Sender>();
    let l = link::get().unwrap();
    if !obs_source_active(s.source) || obs_source_muted(s.source) || !link::recent(&l.player) {
        s.next = 0;
        return;
    }
    l.active.store(link::now(), SeqCst);
    let end = l.written.load(SeqCst);
    let start = l.read.load(SeqCst);
    let n = end.wrapping_sub(start) as usize;
    if n == 0 {
        return;
    }
    if n > link::N || n > 4410 || !link::within(&l.sent, 125) {
        l.read.store(end, SeqCst);
        s.next = 0;
        return;
    }
    let mut samples = [0u32; 4410];
    for (i, pair) in samples[..n].iter_mut().enumerate() {
        *pair = l.samples[(start as usize + i) % link::N].load(SeqCst);
    }
    let now = os_gettime_ns();
    let duration = n as u64 * 1_000_000_000 / 44100;
    let first = now.saturating_sub(duration);
    if s.next.abs_diff(first) > 50_000_000 {
        s.next = first
    }
    let mut audio = Audio {
        data: [std::ptr::null(); 8],
        frames: n as u32,
        speakers: 2,
        format: 2,
        rate: 44100,
        timestamp: s.next,
    };
    audio.data[0] = samples.as_ptr().cast();
    obs_source_output_audio(s.source, &audio);
    s.next += duration;
    l.read.store(end, SeqCst);
}
pub unsafe fn register() {
    let info = Info {
        id: c"cp_player_cable".as_ptr(),
        kind: 0,
        flags: 2,
        name,
        create,
        destroy,
        unused: [0; 9],
        tick: Some(tick),
        render: None,
    };
    obs_register_source_s(&info, size_of::<Info>());
}
