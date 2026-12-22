# Automatic track transitions

## Smooth switching

The playback settings expose independent controls for ordinary transitions
and smart crossfades. `switch_fade_ms` accepts 100–5000 ms, defaults to
5000 ms and uses zero for off. Manual Next, chat skip, explicit selection,
seeking and blocking do not use either transition. A skip during an overlap
discards the outgoing audio when the next source is ready.

When smart crossfade is off, automatic personal-track transitions use
constant-power gains. The gain curve brings both tracks up to useful
levels sooner and rounds the outer 3% of the transition. There is no
tempo detection, bass processing or trimming. The decoded frames and
one third of each recording limit the overlap. A priority viewer request can take over buffered personal
audio as soon as the request is ready. Viewer requests retain their own
playback clocks. For a natural handoff involving a request, apply half
the duration to the outgoing volume and half to the incoming volume with
no early completion or discarded frames. The same ramps can smooth a
repeat, resume or other non-overlapping handoff. Both outputs receive
the same envelope before ducking and individual volume controls.

Playback measurements for future Smart mix playlists are independent of
these envelopes. The regular transition never waits for a measurement.

## Smart crossfade

The panel provides one switch. For compatibility with existing profiles
and the playlist shortcut, zero in `crossfade_seconds` disables the
feature and any valid positive value enables automatic planning.
Saved `crossfade_curve`, `crossfade_bass` and `crossfade_beat` values
do not override the decision for a pair of tracks. The ordinary
duration slider affects ordinary transitions only. Smart crossfade
applies to natural changes between personal tracks including Jam
and playlists. A viewer request on either side keeps its
original start, final frame, priority and refund rules. A manual selection,
a repeated recording or a track resuming partway through uses the standard
handoff. When enabled, smart crossfade takes precedence over ordinary
overlap for eligible personal tracks.

The player prepares transitions after FFmpeg reaches a verified end.
It reserves up to 29 seconds of outgoing PCM and requests up to
21 seconds of incoming PCM for Smart mode. The normal five-second
transition reserves 12 seconds on the outgoing side to give a slow
decoder a head start. A smart transition can use a partial window
when the next decoder stalls for 150 ms after the first six seconds.
The current track keeps playing during preparation.
Previously the decoder could win
too late for a fade or miss EOF entirely. A fallback volume ramp now
starts even if opening the standby stalls. Once audible it finishes
without a jump back to full volume. A new selection, changed audio
route, rule rejection or queue edit can invalidate a pending transition.
The engine rechecks the head before committing. A setting changed after
analysis started can defer the new behavior to the following transition.

## Timing and levels

The overlap is bounded by the buffered audio, one third of each
track's remaining length and a 12-second ceiling. Analysis runs once
on decoded stereo PCM at 44.1 kHz, off the audio thread.

- Use 10 ms RMS blocks. Trim sustained near-silence of at least 150 ms
  with a 40 ms safety margin. Short low-level edges around a rhythmic
  section keep 80 ms before an attack and 160 ms after an ending.
- For longer fades compare 250 ms windows with a reference supported by
  at least two seconds of the same recording. Look inward from the edge.
  Require a weak outer 750 ms and at least 2.25 seconds below 64% of
  the reference. Keep 1.75 seconds of a swell or 1.25 seconds of a
  release around this threshold. A steep drop into noise keeps half a
  second. This works even without a beat and leaves an internal breakdown
  alone if a loud section follows. Compare the outer and inner thirds
  of a sustained quiet passage before treating it as a long fade. Keep
  the steady part of a quiet ending and at least half the active part
  of a steady introduction during this step. The incoming clock includes the skipped
  intro. The panel reports both cuts. Audio files stay intact.
- Estimate tempo between 60 and 200 BPM by autocorrelation of attacks.
  Require four attacks. Try low-frequency attacks when the full-band
  envelope has no reliable pulse. If both estimates fail,
  measure rises across total energy, bass and adjacent-sample differences
  in both channels. Require at least seven supporting peaks distributed
  over half the available passage. [Smart mix](harmonic.md#measurements)
  also uses this detector on its 8 kHz mono samples. It shares the tempo
  limits and phrase classification to rank pairs. Playback chooses the
  actual cuts, timing and filters from the available stereo buffers.
  For similar tempos compare patterns of
  strong and weak beats up to three beats apart and align a beat near
  the middle. Half and double tempos can align on alternating beats.
  Require at least three corresponding attacks spanning a third of the
  actual overlap. A lone coincidence cannot justify a rhythmic match.
- In the absence of a match, five seconds is the starting duration.
  A sustained release or a rising entrance can extend it to nine.
  When the projected mix has a dip or jump of 2.5 dB or more, try
  longer overlaps in half-second steps up to the same limit. Estimate
  power in one-second windows using the planned gain curve. Prefer
  smaller steps and shallower dips, with a penalty for added duration.
  Compare the first and final thirds of the selected overlap. Adjust
  the midpoint and let one source fill space left by the other's
  natural fade. Neither gain exceeds unity. Avoid chasing individual
  transients by keeping these parameters fixed for the entire fade.
- For bass near 150 Hz, prefer a gap between incoming beats near the
  level-adjusted center. Limit conflicting bass patterns to a 650 ms
  handoff. A stereo-linked peak guard limits high peaks during the mix.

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

Prefer an eight-beat overlap for a short change. Allow sixteen beats
for a longer build when the release and the buffered segments support
it. These are targets in 4/4. Four bars at 84 BPM take 11.43 seconds.

When the natural edges lack a clear handoff and both grids are steady,
try pairs of interior beats. Compare sustained levels, changes in bass
and brightness, and shared accents around each candidate. Consider
8, 16 and 32 pulses so a double-time estimate can still cover four
bars. A longer build needs a continuing low end and fading brightness.
Look for a rising section before skipping an audible introduction.
Reject exits followed by returning loud material. Limit additional
cuts to six seconds at the start and eight seconds at the end, within
the same PCM buffers. Neither filenames nor catalogue metadata enter
this decision.

- If the ending loses energy or brightness, bring up the next track
  through the first half. Close a low-pass filter on the old track after
  the swap and taper the outgoing gain over 56% of the remaining interval.
- A dying, relatively quiet ending and an already active entrance favor
  high-pass filters. A soft intro that grows as the old song recedes
  favors low-pass filters. Open the incoming filter before the exchange
  and close the outgoing filter afterward. Ramp volume over 56% of each
  half independently of the shorter bass swap. Reserve headroom according to
  the relative power of the two parts. When the incoming part is more
  than twice as loud in the first half, spread its rise over the whole
  transition. Apply the reverse rule to a dominant ending.
- Transfer the bass in about a third of a beat ending on the incoming
  attack. With no detectable outgoing pulse, only a sustained release
  can use the incoming grid alone. This never reports a rhythmic match.
  The graph plots the applied gain, bass settings and filter strength.
  No echo, loops or extra audio effects are needed.

Auto can also correct accumulating drift when both
grids have at least six regular attacks, the faster tempo is within 8%
of the slower one and enough hits remain in the overlap. The detector avoids stretching half-time guesses. Use stereo waveform similarity overlap-add on the buffered
outgoing ending only, preserving pitch and sharing splice points across
channels. Keep sharp attacks away from seams. Work runs once off the
audio thread. The incoming track, its playback clock and the original
recordings keep their natural timing. Uncertain timing falls back to the existing alignment or
smooth crossfade. Dense vocals, irregular rhythms and weak attacks can
still fool the detector.

## Review fixes

- Fixing both cues to the initial silence trims could miss an earlier
  change of arrangement. Use the selected source range for stretching,
  gain calculations, preview levels and playback position. Synthetic
  stereo pairs exercise both tempo directions and compare the first
  rendered frames with the exact source position. Other tests cover
  quiet active passages, irregular attacks and partial decoder buffers.
- Downsampling the whole incoming buffer after the device reached the
  handoff could consume the 40 ms alignment allowance. Prepare a separate
  capture before waiting and adopt it only on a successful plan. Manual
  Next and ordinary EOF keep an untouched standby capture.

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
- A graph reconstructed from preferences could misrepresent the
  actual transition. Both smart and ordinary fades now supply the
  applied envelope. Test all six channels, shared scale and preserved
  history when toggling smart mode. Show no graph before the first mix.
- A five-second overlap between steady tones had only 2.76 seconds
  with both sources at or above 25% of their reference RMS. Slower
  endpoint easing consumed much of the blend. The new curve measured
  3.90 seconds. With an 18-second linear fade and an eight-second swell,
  anchoring to EOF left only 1.41 seconds above that threshold even
  with a 12-second smart fade. The PCM regression now requires at least
  3.70 seconds and checks the combined level every 10 ms.
- The volume and bass ramps shared a beat fraction, which could open an
  entrance in 165 ms at 174 BPM. Separate the envelopes. The fast
  two-bar fixture checks volume at 10% and 90% and the incoming bass
  after the exchange.

## Verification

Run `cargo test --locked crossfade` for the DSP, timing and queue tests.
On Windows with FFmpeg and two muted output streams, run
`cargo test --locked crossfade -- --ignored --nocapture --test-threads=1`.
The fixture uses 440 Hz in the first track's left channel and 880 Hz
in the second track's right channel. It verifies the 160 ms intro skip,
a pause during overlap, the new clock and a complete second track.
Set `CP_PLAYER_CROSSFADE_SECONDS=12` for 36-second sources with
normalization. A steady beatless pair should get a five-second blend
even when an old profile saved a twelve-second maximum.

The ordinary variant checks that the same quiet intro stays intact and
the transition has no BPM report. Pure PCM tests cover a five-second
constant-power mix, priority handoff and every frame on both outputs for
a short request. Burst tests check that manual Next never starts a fade.

| Mode | Measured overlap | Time between adjacent device callbacks |
| --- | --- | --- |
| Ordinary (5 s) | 4.990 s | 9.40 ms |
| Auto (steady tones) | 4.987 s | 10.10 ms |

These are single loopback runs. Callback spacing measures scheduling.
The fixture does not measure acoustic latency or live OBS output.

An offline comparison against `e03be15` used 12 decoded stereo tracks,
all 132 ordered pairs of different tracks, 29-second tails and 21-second
heads. Render each planned overlap with the Rust mixer and include three
seconds on either side. Measure the largest absolute difference in dB
between successive one-second RMS windows, moving the pair of windows
in 100 ms steps. The median of these maxima fell from 3.77 to 3.58 dB.
21 pairs improved by more than 1 dB and 10 worsened by more than 1 dB.
The measurement includes natural musical changes and different source
positions. It cannot establish listener preference or vocal compatibility.
No recording or per-track timing table is part of the player.
