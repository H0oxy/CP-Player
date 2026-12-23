# Aligning percussion before the ending

## A late transition despite a tempo match

The old planner could report a match after the outgoing drums had stopped.
Faint rhythmic clicks in a coda still supported the estimated period. The
shorter alternatives in the level check could also move an aligned overlap
back into that coda.

Smart playback now checks the decoded edges in
`src/audio/crossfade/analysis/phrase/drums.rs`. This is a playback decision.
It needs no new playlist measurements and does not change the stored
order, audio files, or ordinary crossfade. A detected vocal cue still has
priority. The code only considers similar tempos within the existing 8%
retiming limit.

## Choosing the overlap

1. For each detected transient, find the steepest bass rise within 30 ms.
   Compare the 40 ms on either side. Require sufficient bass relative to
   the full signal and the fourth strongest candidate on the same side.
   The test estimates drum attacks from a stereo mix. It cannot isolate
   the kick or distinguish every bass note from a drum.
2. A gap of five beats or more after the last strong attack suggests a
   coda. Preserve a matched passage that includes at least four real
   attacks and keeps the pickup. Otherwise try 16, 12, 8 and 4 shared
   beats in that order. Leave a release over the incoming track. Reject
   a sustained return of the bass or loud music in the proposed cut.
   The additional cut after edge trimming is limited to 12 seconds.
3. If percussion runs through the ending, keep existing matches. For an
   unmatched pair, try eight shared beats with the final bar underneath
   the new track. Keep the entire remaining ending in this case.
4. Require the opening kick near the start, a kick at the proposed bass
   exchange and at least three quarters of the common hits (all four
   for a short phrase). Estimate the offset from the median across those
   hits. Reject a mean absolute deviation above 13 ms on the analysis
   grid. Rank nearby phases by their bass and treble accents. Four-beat
   grouping assumes common time. Other meters can produce a poor match.

## Playback and checks

Only the buffered outgoing part is stretched. Both channels use the same
splice points. The incoming file keeps its original pitch, speed and
playback clock. The incoming high-pass filter opens before the exchange.
On a long overlap the incoming gain rises in two stages, leaving most of
the increase for the last two beats. The low end changes hands over 0.38
beats just before the new attack. The old high-pass filter then removes
the remaining low frequencies as the old level fades to zero.

The preview reports `drums` for the style and volume curve. The level
check still renders the planned mix, including live normalization, and
can correct the combined gain. It keeps the verified attack timing.
No delayed copy or loop is added to a drum handoff.

Run the crossfade tests with
`cargo test --locked --jobs 1 --bin luma audio::crossfade -- --test-threads=1`.
The generated stereo fixtures check different tempos, the actual
time-stretched kicks, a quiet rhythmic coda, a returning chord, an intact
pickup, a missing incoming kick, and an active ending.

In the local 30-track demo, transition 7 moved from 149.30 s to 139.49 s
in the outgoing recording. The last strong kick occurred near 147.26 s
in that recording. The new overlap lasted 10.15 s. Its bass exchange
finished 8.13 s into the overlap, leaving 2.02 s of filtered release.
An independent 140 Hz low-pass check on the retimed and incoming PCM
found a median absolute difference of 8.5 ms across 16 attacks, with
a maximum of 18 ms. These measurements depend on the recordings.

The largest difference between adjacent K-weighted one-second windows
was about 1.60 dB in both versions. On 400 ms windows the maximum rose
from 3.63 to 9.24 dB. The new window includes a short rest already present
in the second recording, about a second after the bass exchange. Check
both source recordings before treating a short level dip as a playback
gap.

The Windows ZIP was also run twice with isolated settings, muted outputs
and 43-second local excerpts. The live preview reported a 10.15-second
handoff with stored edge hints and 10.24 seconds without them. The second
track continued past the overlap in both runs. The difference includes
the quiet pickup and the device callback position at transfer.

## Extending a short match

A different path handles short exchanges that already line up. The
general pulse detector uses full-band, bass and treble attacks. This
allows repeated rhythmic accents from instruments other than drums.
For a filtered handoff under three seconds without an incoming cut,
`analysis/phrase/extension.rs` tests 16, 8 and 4 extra beats. It keeps
the pickup, retimes only the outgoing part, respects the current budget
and limits the result to eight seconds. A steep natural fade or more than
4% tempo correction rules out the extension.

Each third needs two matched attacks within 20 ms, and at least 58% of
all beat positions must agree. If the device snapshot has no outgoing
grid, a fast incoming pulse can trigger a second search on a fixed final
24 or 12 seconds. The retry only counts when the extended match passes.
This avoids a change of strategy when the device consumes a few extra
blocks before planning. The preview calls this style `phrase`. The gain
curve lets the pickup through early and shares power over the longer
overlap. The incoming high-pass and outgoing low-pass filters keep the
two parts distinct.

In the local 30-track demo this changed transitions 25 and 28. The latter
grew from 2.33 to 7.34 seconds. The largest adjacent K-weighted one-second
level change fell from 2.78 to 1.75 dB. The result stayed above seven
seconds across 21 outgoing buffer lengths with two incoming buffers.
Tests check a displaced grid, missing final hits, a short budget and
invariance to the snapshot start.

With the same 43-second excerpts in the portable player, the previous
snapshot-dependent fallback had selected five seconds with no outgoing
tempo. Two fresh runs of the updated ZIP both reported 190 and 192 BPM,
7.337 seconds of overlap and an intact opening. The second song continued
past eleven seconds in both runs.
