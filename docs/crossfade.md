# Automatic track transitions

## Smooth switching

The playback settings expose independent controls for ordinary transitions
and smart crossfades. `switch_fade_ms` accepts 100–5000 ms, defaults to
5000 ms and uses zero for off. Manual Next, chat skip, explicit selection,
seeking and blocking do not use either transition. A skip during an overlap
discards the outgoing audio when the next source is ready.

When smart crossfade is off, automatic personal-track transitions use
constant-power gains with eased endpoints, without tempo detection, bass processing or silence
trimming. The already buffered audio and one third of each recording limit
the overlap. A priority viewer request can take over buffered personal
audio as soon as the request is ready. Viewer requests retain their own
playback clocks. For a natural handoff involving a request, apply half
the duration to the outgoing volume and half to the incoming volume with
no early completion or discarded frames. The same ramps can smooth a
repeat, resume or other non-overlapping handoff. Both outputs receive
the same envelope before ducking and individual volume controls.

Playback measurements for future Smart mix playlists are independent of
these envelopes. The regular transition never waits for a measurement.

## Smart crossfade

The default maximum smart overlap is 5 seconds. Set `crossfade_seconds` to
1–10 seconds or zero to turn it off. Saved values, including zero,
survive upgrades. The switch and the shortcut on a completed mix both
enable a five-second maximum. It applies to natural changes between personal tracks,
including Jam and playlists. A viewer request on either side keeps its
original start, final frame, priority and refund rules. A manual selection,
a repeated recording or a track resuming partway through uses the standard
handoff. When enabled, smart crossfade takes precedence over ordinary
overlap for eligible personal tracks.

The player prepares transitions after FFmpeg reaches a verified end.
It keeps up to the configured interval plus four seconds of PCM per source,
with the normal four-second buffer as a minimum on the playing side.
The next decoder must deliver its whole analysis window. If it stalls,
the current song continues on its own. Previously the decoder could win
too late for a fade or miss EOF entirely. A fallback volume ramp now
starts even if opening the standby stalls. Once audible it finishes
without a jump back to full volume. A new selection, changed audio
route, rule rejection or queue edit can invalidate a pending transition.
The engine rechecks the head before committing. A setting changed after
analysis started can defer the new behavior to the following transition.

## Timing and levels

The duration is bounded by the buffered audio and one third of each
track's remaining length. The analysis uses 10 ms RMS blocks of stereo
PCM at 44.1 kHz. At least 150 ms below the near-silence threshold can
be trimmed on either edge. A 40 ms margin preserves attacks. With beat
alignment and at least two seconds available, a sustained low-level
lead-in or runout before a clear rhythmic section can also be shortened
within three seconds of spare buffer. Keep 80 ms before the entrance
and 160 ms after the ending. The incoming clock includes the skipped
intro. The panel reports both cuts separately. No audio file is edited.

- `crossfade_beat` enables beat alignment. Autocorrelation of attacks
  estimates tempo between approximately 60 and 200 BPM. The fit requires
  four or more attacks. Try low-frequency attacks when the full-band
  envelope has no reliable pulse. For similar tempos compare patterns of
  strong and weak beats up to three beats apart and line up a beat
  near the middle of the mix and limits the predicted drift. A track
  at double tempo can align every other beat with the slower track.
  Both attacks must occur inside the overlap. For
  conflicting tempos the ordinary fade duration, when enabled, keeps the
  fallback from collapsing to two seconds when more audio is available.
  If tempo is ambiguous,
  only the gain and bass curves apply. Playback speed and pitch stay
  unchanged. A rhythmic match is an estimate, especially with live drums.
- `crossfade_curve` selects `auto`, `fade`, `rise` or `linear`. Auto uses
  eased sine and cosine gains and adjusts their midpoint from the two RMS levels
  measured inside the chosen overlap.
  Fade lowers the old song earlier. Rise brings up the new one earlier.
- `crossfade_bass` enables a complementary low-frequency transfer around
  150 Hz. Auto prefers a gap between incoming beats near the level-adjusted
  center and limits conflicting bass rhythms to a 650 ms handoff.
  A stereo-linked peak guard limits high peaks during the mix.

Each source retains its own normalization. The callback interpolates
precomputed gains and mixes before microphone ducking, headphone and
stream gains. Both outputs stay open. Old mirror frames keep their
place without advancing the new song. Pause saves the outgoing PCM,
filter state and gain progress. Seek and skip discard the overlap.
The private transition report contains downsampled levels, titles,
timing, curve and confident estimates. The transition report is in memory only.

## Review fixes

- The device could consume another block after the alignment calculation.
  Recheck both buffers at handoff and advance the incoming cursor by the
  same amount for a matched pair up to 40 ms late. Larger delays drop the
  match flag. Tests cover a 573-frame delay, pause and resume, and distinct
  attacks 300 frames apart within the same 10 ms analysis block. A clear
  transient can refine the anchor to a sample frame. Isolated clicks and
  ambiguous attacks keep the block estimate.

- Loud material before a short transition shifted the bass crossover from
  60% to 43% despite identical audio at the join. Processing the full
  buffer also let a beat in the preceding verse shorten a beatless ending.
  Keep the longer tempo estimate, verify hits at the join, and compute
  gain from the selected blocks only. PCM tests change both surrounding
  passages and vary the outgoing buffer by a partial block.
- The playlist paired 75 and 150 BPM but playback shortened the transition
  to two seconds. Both now use the same tempo comparison. Tests check actual
  coincidences in both directions for 60/120, 75/150 and 100/200 BPM at
  5, 6 and 10 seconds. The hit threshold scales with mean support per beat
  to avoid losing the fast tempo on longer transitions.
- Refreshing the queue during preparation could open a second decoder for
  the same recording. The cache now skips starts owned by an opening or
  prepared decoder until playback or cancellation. Tests exercise both
  states and cancellation. A 6-second Windows loopback run showed no
  duplicate decoder across 332 process samples.
- Manual Next could open a sixth stream in a five-song burst. The mix
  owned the standby and discarded it when the outgoing recording was
  silent. Next now claims the same decoder, including any intro already
  buffered. If no mix is possible, an unchanged queue head can start
  normally at EOF. The burst test checked the audio fingerprint of each
  song across 20 streamed and 20 cached switches.
- Changing a preset redrew the last mix with new settings and stretched
  each waveform separately. The dock uses the reported envelope, bass
  setting and shared amplitude scale. The canvas test checks a 4:1
  amplitude ratio and an unchanged graph after switching presets.

## Verification

Run `cargo test --locked crossfade` for the DSP, timing and queue tests.
On Windows with FFmpeg and two muted output streams, run
`cargo test --locked crossfade -- --ignored --nocapture --test-threads=1`.
The fixture uses 440 Hz in the first track's left channel and 880 Hz
in the second track's right channel. It verifies the 160 ms intro skip,
a pause during overlap, the new clock and a complete second track.
Set `CP_PLAYER_CROSSFADE_SECONDS=10` to repeat with 30-second sources,
normalization and the maximum overlap.

The ordinary variant checks that the same quiet intro stays intact and
the transition has no BPM report. Pure PCM tests cover a five-second
constant-power mix, priority handoff and every frame on both outputs for
a short request. Burst tests check that manual Next never starts a fade.

| Requested | Measured overlap | Time between adjacent device callbacks |
| --- | --- | --- |
| 1 s | 0.990 s | 10.07 ms |
| 5 s | 4.990 s | 10.09 ms |
| 6 s | 5.990 s | 10.23 ms |
| 10 s | 9.990 s | 10.07 ms |

These are single loopback runs. Callback spacing measures scheduling,
not acoustic latency. A live OBS recording and a remote music catalogue
were outside this fixture.
