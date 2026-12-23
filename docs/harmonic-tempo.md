# Tempo verification in smart mixes

## Unstable estimates at the join

**Symptom.** Repeated accents three eighth notes apart could pull
autocorrelation toward a different tempo. A recording could receive
conflicting values on the playlist and at playback, or a long overlap
could be synchronized to incidental hits.

**Cause.** The most prominent full-band attack need not follow the beat.
Counting hits within a regular grid can favour a busy passage even when
those hits are scattered across the phase of the proposed beat. A vote
from another part of the track can also conceal a tempo change.

**Fix.** Playback and playlist analysis share the detector in
`audio/crossfade/analysis/pulse.rs`. Measure 10 ms changes in the
complete signal, its bass and its upper frequencies. Compare the phase
of their attacks on the beat, eighths and sixteenths. Search a coarse
60–200 BPM range and refine candidates to 0.1 BPM. A replacement grid
requires support in two bands and actual anchors across the passage.
Leave an established half-time or double-time grid alone. With enough
observations, reject even a dense prior estimate when neither the
combined attacks nor a single band corroborates it.

The playlist analyzer in `engine/harmonic/analysis/tempo.rs` works on
8 kHz mono. At each end, inspect the nearest 12 seconds of usable music.
If the pulse is uncertain, try up to 24 seconds at the same endpoint.
Very short clips retain the shorter playback test.

- On longer clips check the effective number of attacks multiplied by
  the sum of squared phase concentrations at the three subdivisions.
  Require a value of 12 locally, or 6 locally and 12 on the wider
  passage. Try offsets of ±0.4 BPM to allow for rounding.
- Keep a vote from a ten-second window only in a tempo family supported
  by at least one edge. Allow half and double time. A lone unsteady
  estimate is insufficient for the whole recording.
- Use the resulting tempo on an unresolved edge only with evidence from
  that edge. This does not mark its grid as steady. A quiet or uncertain
  ending can still have a valid cut estimate and a level profile.

## Interior tempo

**Symptom.** Some recordings have a long opening and closing passage
without reliable attacks. Sorting these by a guessed local BPM can
produce two abrupt tempo changes. The main section can still be regular.

**Fix.** On tracks at least 72 seconds long, allow a separate check
only when both edge profiles exist and all three tempos are unknown.
Read seconds 24–48 from a complete local file. A fresh reader handles
MP4 files whose demuxer accepts a seek after EOF but returns no packets.
A failed second read leaves the existing edges intact. The range scan
never requests the middle. At playback, summarize the same section just
before the circular tail starts overwriting it. Retain the rises of
three log level envelopes at 100 Hz, under 29 kB. Search only after a
complete play. No interior audio is saved.

Compare the phase of the rises at 60–400 pulses per minute. Require a
second band to agree and both halves to confirm the pulse independently
within 1.5 pulses per minute. Fold rates above 200 down one octave.
Use the result only as a track-wide estimate for ordering. Never change
the edge tempos, imply a matched beat or move a cue on this evidence.

**Verification.** One local M4A with quiet ends had a strong internal
pulse around 315.8 events per minute in an independent whole-file
check. Both the native reader and the playback capture returned 158 BPM
with no edge pulse. The reference screenshot listed 190 BPM. The
recordings may be different edits. Tests also cover an abrupt change
in the middle, a flat passage, partial packets, restart and range-only
analysis.

## Updating cached measurements

**Symptom.** An older row with both spectral and shape measurements
appeared complete, so its original tempo was never reconsidered.

**Fix.** The private profile has a `measurement_version` field. Missing
values deserialize as zero. They remain valid for sorting and immediate
reuse across playlists. The first complete playback that can measure
both ends updates the profile in the background. Interrupted playback
cannot erase it. No playlist-wide download is scheduled on upgrade.
Revision 1 covers both edges. Revision 2 records an interior tempo
attempt, including a negative result, to avoid repeating the same work.

The separate `mix_version` on a playlist controls its [ordering](harmonic.md).
After the initial upgrade of enabled mixes, new measurements affect the
next sort. A row is never moved in a playing queue just because its
profile was learned.

## Additional routes for short lists

For lists of up to 64 measured tracks with more than seven movable
entries, compare two additional starting orders. Fold octave-equivalent
tempos together, then visit them in ascending and descending order from
the anchor. The usual refinement and directed edge costs decide whether
to keep a change. Preserve the fixed prefix and the relative order of
identical profiles. The extra passes are skipped on longer playlists.

In the 30-recording check this lowered the total edge cost by 12.8%.
Of 27 joins with both local tempos known, two exceeded 8% drift after
the extra routes, down from four. Six had a level gap of at least 6 dB,
up from five. Every gain in one measure can involve a trade-off in
another. The test measures the sort, before the actual crossfade.

## Long lists

The boundary search can examine at most 64 difficult joins at once.
Above 128 measured songs another refinement pass can address gaps that
were not among the first candidates. Run the existing insertion, window,
exchange and reconnection steps once more without another greedy search.
The first track and the protected opening pair remain fixed. Shorter
lists keep the original pass count.

On a separate deterministic sample of the same 805 cached profiles,
count the [flagged joins](harmonic.md#verification) before and after the
extra pass. Include only transitions with measurements at both edges.
The estimated cost fell in all 15 long runs. The shorter control runs
were unchanged. The runs overlap and do not represent listener ratings.

| Runs × songs | One pass | Final | Total estimated cost change |
|---|---:|---:|---:|
| 20 × 100 | 245/1605 | 245/1605 | 0% |
| 10 × 424 | 268/3388 | 238/3383 | −3.26% |
| 5 × 805 | 228/3272 | 178/3257 | −5.29% |

## Reopening a saved mix

The completion marker used to be lost on exit. The first toggle after
restarting could send every unmeasured row back to the scanner, even
after a successful ranking upgrade. At startup, reconstruct the original
slots of each enabled playlist in a temporary vector of references.
Use those slots and the current settings to rebuild its in-memory marker.
Turning a mix off restores the same sequence. A match on the next toggle
uses the latest saved measurements, including updates from playback.
No failed lookup is stored as a profile. No proxy information is written
to the playlist.

An enabled mix from an older version counts as complete if at least
two saved rows still have useful measurements. Adding or removing a
track or filling in a missing duration sets a private `mix_pending` flag.
Ordering incomplete data while another list owns the scanner also sets
it unless these exact inputs have already been scanned. A ranking
upgrade preserves the flag. On the next normal enable, these lists can
retry missing measurements. A title change alone has no effect.
Closing with the mix disabled also allows retries on a later launch.

A version upgrade previously used the already mixed sequence to break
ties. Toggling the mix could therefore choose other neighbours without
any new measurements. Preserve the existing first measured song and
order all remaining candidates by original slot before optimizing.
Keep unmeasured rows in their original relative order at the end.
With the same anchor and profiles, a refresh and a fresh enable now
produce the same order. A running track keeps its playback position.

Regression tests cover two restarts across a ranking upgrade with one
unmeasured row, edits, a site change, ties after a ranking upgrade and
a second list using saved measurements while the scanner is busy.

The Windows portable check used anonymized copies of two enabled
version 2 lists with 456 and 448 songs. The local server logged no media
requests. Both lists reported full progress at the first response on
each of two launches. There were 452 and 411 usable measurements.
The first refresh, the two toggles and the second launch produced
identical sequences. Disabling restored the original slots each time.
Using the same edge criteria as above, flagged joins changed from
16/295 to 12/312 and from 72/362 to 44/362. The denominator varies
because different neighbours can have both edge measurements.

## Verification

The shared detector tests cover dotted accents, half time, short runs,
a dense false match, coincidental hits and changing tempos. Playlist
tests keep unrelated pulses on opposite ends separate. The persistence
test `cached_tempo_is_usable_until_one_complete_playback_upgrades_it`
loads an earlier row, completes a playback and verifies the updated
measurement after a second restart.

A separate local check decoded 30 user-supplied recordings from the
15 example pairs. Compare integer BPM to the values on the supplied
screenshots within 1%, accepting half and double time. For each pair
the relevant edges are the first track's ending and the second track's
opening. A missing value does not count as a match.

| Measurement | Previous detector | Current detector |
| --- | ---: | ---: |
| Track tempo | 22 / 30 | 29 / 30 |
| Relevant edge | 23 / 30 | 29 / 30 |
| All edges | 46 / 60 | 57 / 60 |

Both ends of one file were uncertain. Its interior estimate differs
from the screenshot as described above. One other edge differed by
slightly more than 1%. The files came from multiple providers and can
differ from the editions in the screenshots. This is a development
comparison. Agreement does not demonstrate exact beat alignment.
