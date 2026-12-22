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
1–12 seconds or zero to turn it off. Saved values, including zero,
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
  A rhythmic match is an estimate, especially with live drums.
- `crossfade_curve` selects `auto`, `fade`, `rise` or `linear`. Auto uses
  eased sine and cosine gains and adjusts their midpoint from the two RMS levels
  measured inside the chosen overlap unless a clear musical change calls
  for one of the layered transitions below.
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

## Automatic transitions on rhythmic material

The reference transitions use different volume and filter envelopes even
when the bass moves at the center. To choose a handoff, Auto compares
short sections around candidate beats. Compress peaks before measuring
sustained level and upper-band changes so one loud kick cannot decide the
transition. Compare accents separately. A gap of exactly one missing beat
between hits or a release just after the last kick can mark a change.

With **Align beats** and **Bass swap** enabled, prefer an eight-beat
overlap for a short change. Allow sixteen beats for a longer build when
the release and time limit support it. These are targets in 4/4. The
recorded attacks, available samples and chosen maximum decide the actual
length. Four bars at 84 BPM take 11.43 seconds, hence the 12-second option.

- If the ending loses energy or brightness, bring up the next track
  through the first half. Close a low-pass filter on the old track after
  the swap and taper the last fraction of a beat to suppress clicks.
- A dying, relatively quiet ending and an already active entrance favor
  high-pass filters. A soft intro that grows as the old song recedes
  favors low-pass filters. Open the incoming filter before the exchange
  and close the outgoing filter afterward. Reserve headroom according to
  the relative power of the two parts.
- Transfer the bass in about a third of a beat ending on the incoming
  attack. With no detectable outgoing pulse, only a sustained release
  can use the incoming grid alone. This never reports a rhythmic match.
  The graph plots the applied gain, bass settings and filter strength.
  No echo, loops or extra audio effects are needed.

Auto with beat alignment can also correct accumulating drift when both
grids have at least six regular attacks, the faster tempo is within 8%
of the slower one and enough hits remain in the overlap. This works
independently of bass swap. The detector avoids stretching half-time
guesses. Use stereo waveform similarity overlap-add on the buffered
outgoing ending only, preserving pitch and sharing splice points across
channels. Keep sharp attacks away from seams. Work runs once off the
audio thread. The incoming track, its playback clock and the original
recordings keep their natural timing. Manual curves skip tempo changes
and sweeps. Uncertain timing falls back to the existing alignment or
smooth crossfade. Dense vocals, irregular rhythms and weak attacks can
still fool the detector.

## Review fixes

- At 90 and 84 BPM the old 4% threshold ruled out synchronization.
  At 175 and 174 BPM a long equal-power mix could mask an active
  entrance. Synthetic stereo fixtures check a four-bar build, a two-bar
  high-pass exchange, a low-pass entrance and a release without a pulse.
  Check pitch, attacks, channel phase and a sustained note under the
  beats. A forced splice on the wrong phase could cancel the note just
  before a kick. Allow about 1 ms of phase search there.
- The outgoing buffer and rendered overlap can now have different lengths.
  Start against the source cursor. Keep 40 ms of the original PCM for
  a late callback, catch up the envelope before the bass exchange and
  drop a stale splice for a plain fade. Tests cover both tempo directions,
  pause, resume, the first and last samples and late handoffs.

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
Set `CP_PLAYER_CROSSFADE_SECONDS=12` to repeat with 36-second sources,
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
| 12 s | 11.980 s | 10.01 ms |

These are single loopback runs. Callback spacing measures scheduling,
not acoustic latency. A live OBS recording and a remote music catalogue
were outside this fixture.
