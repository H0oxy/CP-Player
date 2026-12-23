# Playlist analysis and harmonic ordering

Smart mix is a switch on a personal playlist. Enabling it analyzes and
reorders that list in place. Disabling it restores the original order.
The current song keeps playing and its successor follows the selected
order. Viewer requests and the selected playlist stay unchanged. Renaming
a playlist or updating track metadata keeps the job. Publication checks
the URL sequence and applies the permutation to the latest rows so new
titles and durations survive. Changing the sequence cancels publication.

The playlist file keeps a permutation in `original_order` only while the
mix is on. Each entry maps one playing slot to its original position.
Loading verifies its length and rejects duplicates and out-of-range slots.
The library API exposes only `smart_mix: true` and the current sequence.
Removing a track adjusts its neighbors' original slots. Additions go to
the end of both orders. Switch off before shuffling or dragging tracks.
Earlier versions' separate mixes remain independent playlists.

The private playlist file records `mix_version` (currently 5) alongside `original_order`.
On startup Luma refreshes enabled mixes with an older or missing version,
one playlist at a time. The background task uses saved profiles first and
row annotations second. It never opens a decoder or requests a recording.
It skips a changed track sequence or a disabled mix and stops on a library
write error. A list with fewer than two measurable songs stays pending.
The new permutation is composed with the saved one so switching off still
restores the user's sequence. A successful save prevents repeat work on
the next launch. Normal playback can enrich older measurements without
reordering a running list. Toggle the mix off and on to use those later
measurements in a new ordering. An upgrade preserves the exact order
of an imported mix containing verified adjacent references. Previously
the switch protected these pairs, but startup could still reorder them.
A restart test covers saved local profiles and restoration after upgrade.

Each analyzed row can include `mix_bpm` (beats per minute), `mix_key`
(Camelot code), `mix_intro` and `mix_outro` (seconds). Unknown measurements
are omitted from storage. The dock distinguishes a measured zero seconds
of quiet audio from a missing measurement (a dash). Tracks without useful
measurements keep their relative order at the end. With fewer than two suitable tracks the list stays
unchanged. The dock displays these fields only while the mix is on.

## Measurements

- Prefer completed local cache files. Otherwise resolve the allowed page
  through the configured music route as background work. Read the opening
  and closing 24 seconds as 8 kHz mono. Recordings up to 48 seconds need
  one pass. An unknown duration can leave the ending unavailable.
- Check [tempo candidates](harmonic-tempo.md) from windows of up to ten
  seconds against local attacks in three bands. Prefer the
  group with most support within 3.5%, including half and double time.
  Break ties by direct support, total direct error and proximity to the
  median. Sparse or irregular attacks can still give ambiguous estimates.
- Estimate pitch classes with Goertzel power on half-second Hann windows
  from C2 to B5. Correlate with the Krumhansl–Kessler profiles documented in
  [music21](https://github.com/cuthbertLab/music21/blob/master/music21/analysis/discrete.py).
  Omit low-confidence or ambiguous keys. The [Camelot wheel](https://mixedinkey.com/camelot-wheel/)
  uses A for minor and B for major.
- The intro and outro are estimates of quiet material at either edge.
  Count 100 ms blocks until the first block reaches 45% of that edge's
  90th-percentile amplitude. If silence or hiss dominates the window, use
  the fifth loudest block to require half a second of support. A fully
  silent window has no reference. These measurements do not identify verse,
  chorus or vocal boundaries. Playback confirms cuts from the actual stereo audio.
  Keep the reported duration even when the soft passage has steady energy
  for at least 1.2 seconds. Include such material in the edge comparison.
  To limit isolated peaks, cap the level reference at 1.5 times the tenth
  loudest 10 ms block across the recording's sampled ends, with an 80-unit floor.
- Smart mode starts with the first measurable track. Compare the ending
  of one track to the opening of the next. Use up to ten active seconds
  at each end for key, up to twelve for rhythm and five for level and bass.
  Reuse the Goertzel windows, with no additional downloads. Compare tempo
  including half/double time, Camelot keys, energy, bass and quiet sections.
  Missing local estimates fall back to track-wide estimates. A level gap
  above 4 dB incurs an extra penalty. New profiles also store 12 quantized
  pitch-class amplitudes and the ratio of successive sample differences
  to full-band RMS in dB. Compare normalized pitch-class vectors by cosine
  distance and penalize changes in brightness above 3 dB. Reduce the weight
  of a track-wide key when both local spectra are available.
- Estimate the fit of eight and sixteen beat overlaps near each edge.
  Store pulse stability, sustained and upper-band changes and relative
  level around a possible bass exchange. Ignore windows that do not fit.
  The preview shares the playback pulse detector, tempo limits and
  phrase classification. Two steady, direct beats can qualify for tempo
  correction up to 8%. Penalize competing kicks, simultaneous drops,
  large level changes and pairs with no room for an entrance. Older
  profiles without these measurements still contribute their known data.
  For steady half-time pairs compare eight slow beats with sixteen fast
  beats. Account for both upper bands and the shorter available window
  even if a longer window scores better. With an uncertain local pulse,
  use the whole-track tempo as a secondary check. Existing profiles need
  no rescan. Normal playback can enrich earlier profiles.
  Measurements run once per edge. Comparing two profiles needs no audio
  or heap allocations.
- Version 5 estimates the power through each candidate transition. Old
  shapes use the two sustained level ratios at the midpoint. For steady,
  directly compatible local pulses, fresh profiles compare 8, 16 and
  32 beats within the 12-second playback budget. Each end stores four
  relative RMS values, the bass power share on either side, brightness
  and two 16-bit masks of low and high attacks on eighth-note slots.
  Combine the two power curves with an early, central or late bass
  exchange. Penalize holes, sudden steps, unlike timbres and conflicting
  accents. Retain a quarter of the shortest option's cost in case a
  longer blend is unavailable. These estimates guide ordering only.
  Timing and gain at playback still use the decoded stereo recordings.
- Keep the first track and protect a strong opening pair. Refine both
  greedy and existing routes, preferring the existing one on ties.
  Try earlier insertions for the last 24 songs, solve overlapping
  seven-track paths with both outside neighbors (128 by seven entries),
  then revisit up to 24 costly joins. Version 2 trades adjacent runs
  without reversing them, up to 24 times using a 65 by 65 cost table
  for the 64 costliest joins and free end. Across 5,076 synthetic joins
  on older profiles, 6 dB jumps fell from 290 to 151, tempo jumps over
  8% from 42 to 21 and distant Camelot pairs from 211 to 201.
  Version 3 checks the 24 worst slots for a direct nonadjacent swap.
  Each linear scan evaluates all four affected joins. Up to 64 tracks,
  also try ascending and descending tempos from the fixed opening,
  equating double time. Accept only a lower total cost for actual edges.
  Version 4 also trades two separated runs across four boundaries. It
  checks both ends of each run, keeps all interiors forward and preserves
  the opening. The best two compatible boundary exchanges are found with
  prefix and suffix maxima over the same cost table. Reject an exchange
  if its worst cost rises or it adds a measured level jump of at least
  6 dB. Accept only strictly lower total cost, for up to eight passes.
  Existing mixes are ranked from saved measurements once. At version 4, audio
  measurements remained unchanged. Version 5 enriches them on playback.

  Against the previous build on 5,076 synthetic joins, the new pass
  changed tempo jumps above 8% from 24 to 23, distant keys from 187 to
  185 and level steps of at least 6 dB from 143 to 143.
  The test counts profile differences. It cannot establish listener preference.
  Ordering never changes audio. At playback, [Smart crossfade](crossfade.md#automatic-transitions-on-rhythmic-material)
  can temporarily adjust the outgoing tempo using the decoded audio.

## Resources and verification

A 512-candidate cap could exclude an exact tempo match. Tests place
it last at sizes 512, 513, 514 and 1000, checking equal and double
tempo and stable ties. A 120 BPM fixture now prefers a matching hi-hat
pattern to one shifted by half a beat at equal overall timbre.

One media scan runs per player. Two to four slots cover sampling,
including HTTP bodies, native decoding and measurement after FFmpeg.
The scan starts with one more track than sampling slots. After a batch
of successful scans it admits one more, up to twice the slots (4 to 8).
At most five catalogue lookups can run at once. Two consecutive failures
or a 20-second scan halve the target. During a playback start, reconnect,
selection or a dip below 500 ms of decoded audio, admit one track at a
time. Let in-flight work finish when the target shrinks. A blocking decoder
keeps its slot until it exits even after cancellation. The loudness writer
takes all permits so gain snapshots stay serialized. Playback does not take
these permits. Each scan has a 40 second budget.

The job updates profiles by original index as each scan completes.
Cancellation preserves successful measurements for a restart.

Turning a completed mix off and back on used to rescan failed or silent
rows because both permutations replaced the source array. One session
marker per completed playlist now covers the original URL sequence,
rounded durations, allowed sites and proxy. A match skips all media reads.
The job reports all rows processed, orders the latest profiles and saves.
A regression with 14 measured rows and one silent WAV previously resumed
at 93%. It now makes no second request, even after mixing another list.
[Reopening an enabled mix](harmonic-tempo.md#reopening-a-saved-mix) restores its marker.
Input edits, route changes during a session or reopening with the mix
disabled allow a retry of missing measurements.

## Reuse across playlists

Previously deleting all annotated playlists also lost their measurements.
The worker now checks `mix-profiles-v1.json` before scanning saved mixes
or resolving a recording. Missing entries can still be imported from old
mix annotations. A SHA-256 digest of the canonical key identifies a row.
Each value contains the rounded duration and numeric measurements with a
Camelot mode. Optional head and tail profiles keep old cache entries
readable. A full play can update a legacy row, even one with complete
edges from the previous tempo detector, without a network rescan.
Known durations must agree within one second. There are no
media links, titles, user identities, listening timestamps or audio samples
in this file. It holds up to 10,000 rows. At capacity, 250 entries are
evicted at once. Deleting the index while the player is closed resets it.

The playback producer samples the existing 44.1 kHz stereo data before
mixing, including the untrimmed incoming crossfade head. An unknown
initial duration can be confirmed during playback. A measured ending
can then complete a partial profile. The producer keeps an
opening window and a circular tail, each up to 384,000 bytes of 8 kHz
mono PCM. A [tempo check inside the song](harmonic-tempo.md#interior-tempo)
can use another 29 kB of level changes. Seeking, incomplete decoding
and complete profiles skip the background job. A single worker runs after
the decoder reaches the expected end. Playback never waits for this job.
Dirty snapshots are saved atomically, at most once per 15 seconds during
scanning and on completion or orderly exit. A failed write is retried.

## Reading remote recordings

The native path uses Symphonia and a Rust Opus decoder. Direct files
still require an allowed site. YouTube still uses yt-dlp for extraction,
preferring an indexed HTTPS audio-only M4A rendition. Extraction can
dominate the first scan, especially on slower connections.

The job reuses HTTP connections on the configured route. Known long
recordings can fetch both ends concurrently. Each edge is capped at
768 KiB for compressed audio or 5 MiB for a direct WAV with a known
duration. Short recordings use one request up to twice that size.
Unknown lengths can require a second request after the first response.
Validate response ranges, size, available validators and any overlap.
Reject redirects, reads in the missing middle and inconsistent endings.
No temporary audio file is written for these reads.

On a fragmented YouTube M4A, seeking through a gap originally failed
because the reader visited every movie fragment. For a flat segment
index with adjacent media, validate the total duration, keep complete
fragments covering at least 24 seconds on each side and shorten the
in-memory index to these fragments. If a WebM seek lands in the following
cluster it can skip almost five seconds. Start six seconds early and trim
by presentation timestamp. Check EOF within 250 ms of the predicted
ending to catch imprecise variable-bitrate MP3 seeks.

If the native path cannot sample a source, use the existing FFmpeg
decoder with the same route and playback restrictions. Direct FFmpeg
probing returns opening samples. Other long recordings can sample both
ends concurrently within the shared decoder budget.

## Progress and cancellation

The dock reports fractional progress and updates the finish estimate
in place. A second annotated playlist can toggle during another scan.
Sort its saved profiles off the engine lock and check the URL sequence
again before publishing. The scanner keeps its progress and job ID.
The regression holds all decoder permits and edits the second list
between sorting and publication, avoiding a race in the test itself.
Late polling cannot undo cancellation. The switch accepts a measured
zero-second edge.

The server returns `eta_seconds` from elapsed monotonic time and the
number of new samples, including parallel work. The dock counts down
between completions. It shows an estimate pending the first sample
or after expiry and labels the ordering and saving phases separately.

Cancellation and shutdown abort outstanding requests and discard late results. Once
the new order has entered the library, the regular asynchronous
library writer publishes it. A write failure keeps the mix available for
the normal retry action and appears in analysis status.

## Verification

Before the [second pass](harmonic-tempo.md#long-lists), versions 3 and 2 were compared
on 805 numeric profiles, shuffled deterministically before each run. Each row
counts a join once if the five-second relative level gap was at least
6 dB, local tempo differed by over 8% after octave folding, or the local
Camelot distance exceeded one step. Only joins with both edge profiles
count. Missing keys or tempos contribute no flag for that criterion.

| Runs × tracks | Version 2 | Version 3 |
|---|---:|---:|
| 50 × 30 | 360/1184 (30.4%) | 309/1187 (26.0%) |
| 20 × 100 | 286/1562 (18.3%) | 204/1561 (13.1%) |
| 10 × 424 | 397/3358 (11.8%) | 257/3378 (7.6%) |
| 5 × 805 | 375/3239 (11.6%) | 239/3275 (7.3%) |

Across the 424-track runs, median/95th-percentile level gaps went from
2/7 to 2/6 dB, Camelot distances from 1/2 to 1/1 and tempo differences
from 1.77/6.74% to 1.88/6.59%. Average ordering time in an optimized
standalone run grew from about 14 to 16 ms. Across 12 synthetic sets of
424 profiles with octave errors and missing measurements, flagged joins
fell from 413 to 291 out of 5,076. These are proxies from overlapping
samples of one index and numerical fixtures. No listening test was run.

Tests cover recognition on synthetic chords and beats, stable ordering,
unknown rows, stale edits, cancellation, shutdown and write failure.
Refresh tests cover old saved mixes, a second launch, inactive mixes,
current and next tracks, viewer requests and restoration of the original
order after saving.
The ignored FFmpeg tests use loopback WAV files and a cached recording
with separate intro and outro windows. Run them with
`cargo test --locked engine::harmonic -- --include-ignored`.

Historical loopback measurements with `CP_PLAYER_MIX_SAMPLES=424`
fell from 67.87 s with separate probes and two slots to 17.56/17.35 s
(BPM/Smart) with one request per file and four slots. Reordering the
snapshot took 15 ms, 38–39 ms on restart offline. Native debug and
release took 15.86/12.87 s, 15/16 ms to reorder and 18/15 ms on restart
after deleting the annotated playlists. Network delays were simulated.
Range tests cover concurrent reads, changed entity tags, gaps and
FFmpeg fallback. To time a public YouTube recording longer than 48 s,
set `CP_PLAYER_MIX_PROBE` to its URL and run the ignored
`time_public_recording` test with `--nocapture`. One 213 s recording
took 9.86 s to resolve, 175 ms to analyze natively and 390 ms through
sequential FFmpeg reads in release mode. Both returned 114 BPM, 4A and
a 0.6 s opening. Ending estimates were 10.4 and 10.9 s. Other requests
timed out. These measurements do not predict provider latency.

A 149 s stereo AAC (ordinary and fragmented MP4), WebM Opus and MP3
fixture checks local and ranged reads against FFmpeg. Both paths must
agree on tempo and key and place quiet boundaries within 0.1 s. Real
recordings and rounded catalogue durations can differ.

The cancellation test blocks one file until another is analyzed, then
restarts without publishing an incomplete playlist. The browser check
covered narrow and wide layouts, both languages and a simulated 424-song job.
