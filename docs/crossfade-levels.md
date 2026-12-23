# Local level matching

## Why the join can sound abrupt

Two tracks normalized to similar integrated loudness can still have
very different levels at the join. Previously the incoming gain always
reached unity at the last mixed frame. A quiet opening could then be
exposed several decibels below the outgoing song. Changing the duration
alone could move this drop without reducing it.

## Choosing the gains

After the planner chooses the actual source ranges, both ordinary and
smart personal-track overlaps pass through `crossfade/dynamics.rs`.
The planner works on decoded stereo samples outside the device callback.
It reuses the 44.1 kHz K-weighting meter. For live normalization, private
copies advance to the planned join. The playback meters keep their state.

- Use medians of 250 ms blocks. Compare the first and last two seconds
  of the outgoing region with up to 1.5 seconds before the handoff and
  two seconds after it on the incoming side. Shorter overlaps use the
  available portion. These are local energy estimates, not track LUFS.
- Leave short overlaps, insufficient lookahead, very low levels and
  strongly changing endings alone. Require a consistent gap above
  2.5 dB. Leave 2 dB of contrast and cap the entrance adjustment at
  ±6 dB by default. Smart mode allows up to +8 dB for a quieter incoming
  source when at least six seconds remain for the return and the two
  local medians differ by less than 3 dB. Limit positive adjustments
  using stereo peaks through the return. A full-scale hit can rule out
  a boost.
- Aim for a gradual change in combined power. Apply the same bounded
  correction to each source's level and its bass subtraction, so the
  planned bass exchange stays in place. The stereo peak guard remains
  active during the overlap and gain return.
- After the last mixed frame, return smoothly to the current source
  level over at most eight seconds, within the buffered audio. The return
  uses the incoming source clock. It does not extend the overlap or
  consume more samples than normal playback. A stalled transfer that
  falls back to a plain curve also clears the planned adjustment.

The transition graph shares one amplitude scale between the tracks.
Filter strength keeps its own 0–1 scale. The report shows the signed
entrance adjustment and return time. No playlist analysis, new settings,
or persistent track data are required.

## Quiet entrances

Smart mode can try a sixteen-beat overlap when a steady outgoing pulse
meets a sustained opening about 5–12 dB quieter and the complete intro
has no reliable grid. Check the first candidate phrase for a compatible
local tempo. Without that local evidence require repeated beats in the
actual ending. Reject unstable levels and conflicting pulses.

Open the incoming low-pass filter in the first half, then introduce a
high-pass filter on the outgoing song. Transfer bass between 9/16 and
13/16 of the overlap. This choice keeps the audible introduction and
does not imply phase synchronization. The ordinary mode uses level
matching without filter sweeps.

The [Spotify menu and examples](mydata/spotify_transition_options.txt)
preserve the user's Russian screenshots as reference data. The labels
describe observed settings. They do not specify the selection algorithm.
Luma uses signal measurements and never looks up a track name.

## Verification

An earlier offline run used the supplied versions of Every Time and Магдалина,
decoded to 44.1 kHz stereo with the player's normalizer. Compare RMS in
the two seconds immediately before the overlap against the two seconds
immediately after it. The original 5.00 s mix dropped 8.18 dB. The initial
8.735 s overlap dropped 1.83 dB with a +6 dB entrance and an 8 s return.
Both skipped 170 ms at the start. The local estimates were 110 BPM on
each side. The outgoing beat phase was uncertain, so the report kept
`matched=false`. The quiet passage before the vocal remains audible.
This comparison predates [vocal-aware processing](crossfade-auto.md#lead-entrances).
The measurements describe this pair and window only.

PCM tests cover both directions, peak protection, low signals, live
normalization, recovery across device blocks and late fallback. Panel
tests cover the shared scale, independent filter range and report text.
