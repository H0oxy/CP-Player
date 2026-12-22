# Playlist analysis and harmonic ordering

Smart mix is a switch on a personal playlist. Enabling it analyzes and
reorders that list in place. Disabling it restores the original order.
The current song keeps playing and its successor follows the selected
order. Viewer requests and the selected playlist stay unchanged. Renaming
a playlist keeps the job. Editing or deleting its tracks cancels publication.

The playlist file keeps a permutation in `original_order` only while the
mix is on. Each entry maps one playing slot to its original position.
Loading verifies its length and rejects duplicates and out-of-range slots.
The library API exposes only `smart_mix: true` and the current sequence.
Removing a track adjusts its neighbors' original slots. Additions go to
the end of both orders. Switch off before shuffling or dragging tracks.
Earlier versions' separate mixes remain independent playlists.

The private playlist file records `mix_version` alongside `original_order`.
On startup Luma refreshes enabled mixes with an older or missing version,
one playlist at a time. The background task uses saved profiles first and
row annotations second. It never opens a decoder or requests a recording.
It skips a changed snapshot or a disabled mix and stops on a library
write error. A list with fewer than two measurable songs stays pending.
The new permutation is composed with the saved one so switching off still
restores the user's sequence. A successful save prevents repeat work on
the next launch. Normal playback can enrich older measurements without
reordering a running list. Toggle the mix off and on to use those later
measurements in a new ordering.

Each analyzed row can include `mix_bpm` (beats per minute), `mix_key`
(Camelot code), `mix_intro` and `mix_outro` (seconds). Unknown measurements
are omitted. Tracks without useful measurements keep their relative
order at the end. With fewer than two suitable tracks the list stays
unchanged. The dock displays these fields only while the mix is on.

## Measurements

- Prefer completed local cache files. Otherwise resolve the allowed page
  through the configured music route as background work. Read the opening
  and closing 24 seconds as 8 kHz mono. Recordings up to 48 seconds need
  one pass. An unknown duration can leave the ending unavailable.
- Use the crossfade beat detector on 10 ms RMS measurements in windows
  of up to ten seconds. Report the median detected tempo. Sparse or irregular
  attacks can give an ambiguous tempo or half/double the perceived tempo.
- Estimate pitch classes with Goertzel power on half-second Hann windows
  from C2 to B5. Correlate with the Krumhansl–Kessler profiles documented in
  [music21](https://github.com/cuthbertLab/music21/blob/master/music21/analysis/discrete.py).
  Omit low-confidence or ambiguous keys. The [Camelot wheel](https://mixedinkey.com/camelot-wheel/)
  uses A for minor and B for major.
- The intro and outro are estimates of quiet material at either edge.
  Count 100 ms blocks until the first block reaches 45% of that edge's
  90th-percentile amplitude. These measurements do not identify verse,
  chorus or vocal boundaries. Loud openings can have zero intro.
- Smart mode starts with the first measurable track. Compare the ending
  of one track to the opening of the next. Use up to ten active seconds
  at each end for key, up to twelve for rhythm and five for level and bass.
  Reuse the Goertzel windows, with no additional downloads. Compare tempo
  including half/double time, Camelot keys, energy, bass and quiet sections.
  Missing local estimates fall back to track-wide estimates.
- Estimate the fit of eight and sixteen beat overlaps near each edge.
  Store pulse stability, sustained and upper-band changes and relative
  level around a possible bass exchange. Ignore windows that do not fit.
  The preview shares the playback pulse detector, tempo limits and
  phrase classification. Two steady, direct beats can qualify for tempo
  correction up to 8%. Penalize competing kicks, simultaneous drops,
  large level changes and pairs with no room for an entrance. Older
  profiles without these measurements still contribute their known data.
  Measurements run once per edge. Comparing two profiles needs no audio
  or heap allocations.
- A nearest neighbor search alone could strand a poor match at the end.
  Keep the first track and protect a strong opening pair while refining
  the greedy route. Try earlier insertions for the last 24 songs. Find
  the cheapest directed path in overlapping windows of up to seven tracks,
  counting both outside neighbors. Revisit up to 24 costly joins across
  the list. Also refine the existing sequence and keep the cheaper route,
  favoring the existing sequence on ties. The window cost table is bounded
  at 128 by seven entries regardless of playlist size.
  On 424 deterministic synthetic profiles, total transition cost decreased
  from 488.23 to 455.96. This measures the ranking function only.
  Ordering never changes audio. At playback, [Smart crossfade](crossfade.md#automatic-transitions-on-rhythmic-material)
  can temporarily adjust the outgoing tempo using the decoded audio.

## Resources and verification

The old 512-candidate window started at the lowest tempo. Adding a 514th
song could push an exact 160 BPM match to the end of the playlist. Tests
place the best match last at sizes 512, 513, 514 and 1000 and check both
equal and double tempo while preserving the order of tied tracks.

One playlist job runs per player. A serial scan used to wait for each
lookup, both FFmpeg reads and CPU measurement before starting the next
song. Up to five tracks can now be in flight. Two to four slots cover
sampling, including HTTP bodies and native decoding. A blocking decoder
keeps its slot until it exits even after cancellation. The loudness writer
takes all permits so gain snapshots stay serialized. Playback does not take
these permits. Each scan has a 40 second budget.

The job updates profiles by original index as each scan completes. A
restart of the same unchanged playlist reuses successful measurements
even after cancellation. Invalid profiles are retried. The last job's
profiles stay in memory until a different playlist runs or the player
closes.

## Reuse across playlists

Previously deleting all annotated playlists also lost their measurements.
The worker now checks `mix-profiles-v1.json` before scanning saved mixes
or resolving a recording. Missing entries can still be imported from old
mix annotations. A SHA-256 digest of the canonical key identifies a row.
Each value contains the rounded duration and numeric measurements with a
Camelot mode. Optional head and tail profiles keep old cache entries
readable. A full play enriches legacy rows without a network rescan.
Known durations must agree within one second. There are no
media links, titles, user identities, listening timestamps or audio samples
in this file. It holds up to 10,000 rows. At capacity, 250 entries are
evicted at once. Deleting the index while the player is closed resets it.

The playback producer samples the existing 44.1 kHz stereo data before
mixing, including the untrimmed incoming crossfade head. It keeps an
opening window and a circular tail, each up to 384,000 bytes of 8 kHz
mono PCM. Seeking, incomplete decoding and detailed measurements skip the
background job. A single blocking worker computes the measurements after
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

The dock used to round 1 of 424 to zero percent and replace the cancel
button every second. It now updates the counts and native progress value
in place, with a decimal percentage and a local finish time. A different
playlist links back to the active job. Late polls cannot undo cancellation.

The server returns `eta_seconds` based on elapsed monotonic time and the
number of newly scanned tracks. The first batch accounts for overlapping
work. The dock counts down between completions and shows an estimating
message until a sample arrives or if the estimate expires. The final
ordering and save phases have separate labels.

Cancellation and shutdown abort outstanding requests and discard late results. Once
the new order has entered the library, the regular asynchronous
library writer publishes it. A write failure keeps the mix available for
the normal retry action and appears in analysis status.

## Verification

Tests cover recognition on synthetic chords and beats, stable ordering,
unknown rows, stale edits, cancellation, shutdown and write failure.
Refresh tests cover old saved mixes, a second launch, inactive mixes,
current and next tracks, viewer requests and restoration of the original
order after saving.
The ignored FFmpeg tests use loopback WAV files and a cached recording
with separate intro and outro windows. Run them with
`cargo test --locked engine::harmonic -- --include-ignored`.

The delayed loopback fixture with `CP_PLAYER_MIX_SAMPLES=424` took 67.87
seconds with two slots and separate probes. With four slots and one
request per file it took 17.56 seconds in BPM mode and 17.35 seconds in
Smart mode. Reordering the same snapshot took about 15 ms. A new player
sorted the original playlist in Smart mode in 38–39 ms with the HTTP
server stopped. The native debug build took 15.86 seconds on the same
fixture, 15 ms for another ordering and 18 ms after restarting with both
annotated playlists deleted. The native release build measured 12.87 s,
16 ms and 15 ms respectively. These short synthetic WAV files and simulated
network delays do not predict provider latency.

Range tests use a barrier to prove both reads overlap, reject a changed
entity tag and check that the missing middle is inaccessible. A separate
fixture rejects finite ranges and requires the FFmpeg fallback. To time
one public YouTube recording longer than 48 seconds, set
`CP_PLAYER_MIX_PROBE` to its URL and run the ignored `time_public_recording`
test with `--nocapture`. The timing separates lookup, native reads and
sequential FFmpeg reads of the same stream.

One public 213-second YouTube recording took 9.86 seconds to resolve.
The release build then read and analyzed its edges in 175 ms. Sequential
FFmpeg reads plus measurement took 390 ms. Both measured 114 BPM, 4A
and 0.6 s of quiet opening. The ending estimates were 10.4 and 10.9 s.
Other runs timed out on individual media requests. This comparison
measures one successful request pair, not typical end-to-end throughput.

The codec comparison generates a 149-second stereo recording in AAC
(ordinary and fragmented MP4), WebM Opus and MP3. It tests a local file
and separated byte ranges. Both paths must agree with the FFmpeg tempo
and key and place quiet boundaries within a tenth of a second on this
fixture. Real material and rounded catalogue durations can differ.

The cancellation test blocks one file until another is analyzed, then
restarts without publishing an incomplete playlist. The browser check
covered narrow and wide layouts, both languages and a simulated 424-song job.
