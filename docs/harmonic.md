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

One analysis runs per player. FFmpeg sampling and offline loudness analysis
share a background slot. Playback does not require that slot. Each track
has a 40 second budget. Input windows stay in memory only for measurement.
Repeat sorting of an unchanged source reuses the most recent measurements.
The player retains no analysis recording and writes no temporary analysis
database.

Cancellation and shutdown abort the task and release its decoder. Once
the complete playlist has entered the library, the regular asynchronous
library writer publishes it. A write failure keeps the mix available for
the normal retry action and appears in analysis status.

Tests cover recognition on synthetic chords and beats, stable ordering,
unknown rows, stale edits, cancellation, shutdown and write failure.
The ignored FFmpeg tests use loopback WAV files and a cached recording
with separate intro and outro windows. Run them with
`cargo test --locked engine::harmonic -- --include-ignored`.
