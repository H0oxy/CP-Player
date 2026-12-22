# Playlist analysis and harmonic ordering

The action in a personal playlist builds a separate playlist. It leaves the
original tracks, playback position, active playlist and viewer requests
unchanged. A second analysis can start after completion or cancellation.
A renamed playlist keeps the job. Editing its track array or deleting the
playlist invalidates the job before the copy can be published.

Each row in the copy can include `mix_bpm` (beats per minute), `mix_key`
(Camelot code), `mix_intro` and `mix_outro` (seconds). Unknown measurements
are omitted. Tracks missing the requested measurement keep their relative
order at the end. Fewer than two suitable tracks means no copy is created.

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
- Smart mode starts with the first measurable track. Pick each following
  track by tempo proximity (including half/double time), key compatibility
  and how closely its intro matches the preceding outro. Search all remaining
  tracks until the best possible score is found. Original order breaks ties.
  The single-attribute modes sort ascending with stable ties. No audio
  is time-stretched.

## Resources and verification

The old 512-candidate window started at the lowest tempo. Adding a 514th
song could push an exact 160 BPM match to the end of the playlist. Tests
place the best match last at sizes 512, 513, 514 and 1000 and check both
equal and double tempo while preserving the order of tied tracks.

One playlist job runs per player. A serial scan used to wait for each
lookup, both FFmpeg reads and CPU measurement before starting the next
song. Up to five tracks can now be in flight, with two to four concurrent
FFmpeg sampling operations depending on available processors. The
loudness writer takes all permits so gain
snapshots stay serialized. Playback does not take these permits. Each
track has a 40 second budget.

The job updates profiles by original index as each scan completes. A
restart of the same unchanged playlist reuses successful measurements
even after cancellation. Invalid profiles are retried. The last job's
profiles stay in memory until a different playlist runs or the player
closes. Luma retains no analysis recording and writes no analysis database.

Previously, starting another playlist or restarting Luma caused a repeat
scan even when mixes in the library already held the measurements. The
worker now matches canonical recording URLs against saved mixes, rejecting
malformed keys and known durations that differ by more than one second.
Deleting all copies with annotations discards that persistent reuse.
Direct audio uses the first decoder for both duration and opening samples.
YouTube analysis accepts an audio-only result without a second video lookup.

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

Cancellation and shutdown abort the task and release its decoder. Once
the complete playlist has entered the library, the regular asynchronous
library writer publishes it. A write failure keeps the mix available for
the normal retry action and appears in analysis status.

## Verification

Tests cover recognition on synthetic chords and beats, stable ordering,
unknown rows, stale edits, cancellation, shutdown and write failure.
The ignored FFmpeg tests use loopback WAV files and a cached recording
with separate intro and outro windows. Run them with
`cargo test --locked engine::harmonic -- --include-ignored`.

The delayed loopback fixture with `CP_PLAYER_MIX_SAMPLES=424` took 67.87
seconds with two slots and separate probes. With four slots and one
request per file it took 17.56 seconds in BPM mode and 17.35 seconds in
Smart mode. Reordering the same snapshot took about 15 ms. A new player
sorted the original playlist in Smart mode in 38–39 ms with the HTTP
server stopped. These short synthetic WAV
files and simulated network delay do not predict provider latency.
The cancellation test blocks one file until another is analyzed, then
restarts without publishing an incomplete playlist. The browser check
covered narrow and wide layouts, both languages and a simulated 424-song job.
