use super::*;
use crate::audio::Playback;
use serde_json::json;

fn speaking(duck: &Ducker, monitor: bool) {
    duck.configure(&json!({"ducking":true, "ducking_reduction":12,"ducking_monitor":monitor}));
    duck.0.status.store(LISTENING, Relaxed);
    duck.0.voice_until.store(u64::MAX, Relaxed);
    assert_eq!(duck.status(), "speaking");
}

#[test]
fn meter_rejects_clicks_and_respects_channel_count_and_callback_boundaries() {
    let mut mono = Meter::new(48000, 1);
    assert!(!mono.active(&[0.01f32; 960], 0.001));
    assert!(!mono.active(&[1f32; 480], 0.001));
    assert!(!mono.active(&[0f32; 480], 0.001));
    assert!(!mono.active(&[0.1f32; 959], 0.001));
    assert!(mono.active(&[0.1f32], 0.001));
    let mut stereo = Meter::new(44100, 2);
    assert!(!stereo.active(&[0i16; 1764], 0.01));
    assert!(!stereo.active(&[8192i16; 1763], 0.01));
    assert!(stereo.active(&[8192i16], 0.01));
    assert!(!stereo.active(&[32768u16; 1764], 0.01));
}

#[test]
fn quiet_syllables_extend_speech_but_room_noise_does_not_hold_it_forever() {
    let mut meter = Meter::new(48000, 1);
    let quiet = [0.06f32; 480];
    assert!(!meter.active(&quiet, 0.01));
    assert!(meter.active(&[0.2f32; 960], 0.01));
    for _ in 0..25 {
        assert!(meter.active(&quiet, 0.01));
    }
    assert!(!meter.active(&quiet, 0.01));
    assert!(!meter.active(&[0.2f32; 480], 0.01));
    assert!(!meter.active(&quiet, 0.01));
}

#[test]
fn pauses_renew_the_hold_and_recovery_uses_the_configured_duration() {
    let duck = Ducker::default();
    duck.configure(&json!({"ducking":true,"ducking_release_ms":1400}));
    duck.0.status.store(LISTENING, Relaxed);
    duck.extend_voice(100);
    assert_eq!(duck.0.voice_until.load(Relaxed), 1300);
    duck.extend_voice(1100);
    assert_eq!(duck.0.voice_until.load(Relaxed), 2300);
    let mut block = duck.block(false);
    for _ in 0..RATE / 20 {
        block.split([10000; 2]);
    }
    drop(block);
    duck.0.voice_until.store(0, Relaxed);
    let mut block = duck.block(false);
    for _ in 0..RATE * 7 / 10 {
        block.split([10000; 2]);
    }
    // At halfway the attenuation is 6 dB, half of 12 dB.
    assert!((4990..5040).contains(&block.split([10000; 2]).0[0]));
    for _ in 0..RATE * 71 / 100 {
        block.split([10000; 2]);
    }
    assert_eq!(block.split([10000; 2]).0[0], 10000);
}

#[test]
fn release_eases_in_and_out_across_callbacks_and_speech_can_interrupt_it() {
    let d = Ducker::default();
    d.configure(&json!({"ducking":true,"ducking_reduction":14,"ducking_release_ms":1000}));
    d.0.status.store(LISTENING, Relaxed);
    d.0.voice_until.store(u64::MAX, Relaxed);
    let render = |n: usize| {
        let mut sample = 0;
        for _ in 0..n {
            let mut b = d.block(false);
            for _ in 0..RATE / 100 {
                sample = b.split([10000; 2]).1[0];
            }
        }
        sample
    };
    let floor = render(5);
    d.0.voice_until.store(0, Relaxed);
    let early = render(10);
    assert!((floor..floor + 110).contains(&early));
    d.0.voice_until.store(u64::MAX, Relaxed);
    assert_eq!(render(4), floor);
    d.0.voice_until.store(0, Relaxed);
    assert!((4420..4510).contains(&render(50)));
    assert!((9980..=10000).contains(&render(49)));
    assert_eq!(render(1), 10000);
}

#[test]
fn stale_input_cannot_replace_the_new_choice_or_leave_the_mix_ducked() {
    let duck = Ducker::default();
    assert_eq!(duck.status(), "off");
    duck.configure(&json!({"ducking":true, "ducking_device":"first"}));
    let mut selected = duck.0.device.subscribe();
    assert!(duck.publish(&selected, LISTENING));
    assert_eq!(duck.status(), "listening");
    duck.configure(&json!({"ducking":true, "ducking_device":"first", "ducking_threshold":-42}));
    assert!(!selected.has_changed().unwrap());
    duck.configure(&json!({"ducking":true, "ducking_device":"second"}));
    assert!(!duck.publish(&selected, FAILED));
    assert_eq!(duck.status(), "connecting");
    assert_eq!(selected.borrow_and_update().as_deref(), Some("second"));
    assert!(duck.publish(&selected, FAILED));
    assert_eq!(duck.status(), "unavailable");
    assert_eq!(duck.block(false).split([25, 30]).0, [25, 30]);
    duck.configure(&json!({"ducking":false}));
    assert!(!duck.publish(&selected, LISTENING));
    assert_eq!(duck.status(), "off");
}

#[test]
fn one_envelope_survives_handoff_and_releases_smoothly_on_disable() {
    let first = Playback::new();
    let duck = first.ducker();
    speaking(&duck, false);
    let frame = [10000, -10000];
    let mut gain = 10000;
    {
        let mut block = duck.block(false);
        for _ in 0..(RATE / 20) {
            let (own, stream) = block.split(frame);
            assert_eq!(own, stream);
            assert_eq!(own[0], -own[1]);
            assert!((0..=8).contains(&(gain - own[0])));
            gain = own[0];
        }
    }
    assert_eq!(gain, 2511);
    let next = first.successor().ducker();
    assert_eq!(next.block(false).split(frame).0[0], gain);
    next.configure(&json!({"ducking":false}));
    let mut block = next.block(false);
    for _ in 0..RATE {
        let own = block.split(frame).0;
        assert!((0..=1).contains(&(own[0] - gain)));
        gain = own[0];
    }
    assert_eq!(gain, 10000);
}

#[test]
fn mirrored_signal_is_attenuated_once_without_changing_user_volume_or_timing() {
    for monitor in [false, true] {
        let playback = Playback::new();
        playback.volume(0.5, 0.75);
        speaking(&playback.ducker(), monitor);
        let mut b = playback.buffers.lock();
        b.broadcast_stream = true;
        b.mirror = Some(Default::default());
        let frames = RATE / 20;
        for _ in 0..frames {
            b.pcm.extend(
                [10000i16, -10000]
                    .map(i16::to_le_bytes)
                    .into_iter()
                    .flatten(),
            );
        }
        let mut out = vec![0; frames * 2];
        assert_eq!(b.render(&mut out), frames);
        assert_eq!(out[out.len() - 2], if monitor { 1255 } else { 5000 });
        assert_eq!(b.render_mirror(&mut out), frames);
        assert_eq!(out[out.len() - 2], 1883);
        assert_eq!(b.volume, [0.5, 0.75]);
        assert_eq!(b.frames, frames as u64);
        assert_eq!(b.stream_frames, b.frames);
        assert_eq!(b.stream_position, b.frames);
    }
}

#[test]
fn malformed_saved_device_never_opens_the_default_microphone() {
    let dir = tempfile::tempdir().unwrap();
    let settings = json!({"ducking":true, "ducking_device":null, "ducking_threshold":200,
        "ducking_reduction":-4, "crossfade_seconds":-2, "crossfade_curve":"unknown"});
    std::fs::write(dir.path().join("player.json"), settings.to_string()).unwrap();
    let settings = crate::store::settings(dir.path());
    assert_eq!(settings["ducking"], false);
    assert_eq!(settings["ducking_threshold"], -36);
    assert_eq!(settings["ducking_reduction"], 12);
    assert_eq!(settings["crossfade_seconds"], 5);
    assert_eq!(settings["crossfade_curve"], "auto");
}
