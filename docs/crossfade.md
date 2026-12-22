# Adaptive crossfade

## Playback

Set `crossfade_seconds` to a maximum of 1–10 seconds. Zero leaves the
feature off. It applies to natural changes between personal tracks,
including Jam and playlists. A viewer request on either side keeps its
original start, final frame, priority and refund rules. A manual selection,
a repeated recording or a track resuming partway through uses the standard
handoff.

The player prepares transitions after FFmpeg reaches a verified end.
It keeps up to the configured interval plus one second of PCM per source,
with the normal four-second buffer as a minimum on the playing side.
The next decoder must deliver its whole analysis window. If it stalls,
the current song continues on its own. A new selection, changed audio
route, rule rejection or queue edit can invalidate a pending transition.
The engine rechecks the head before committing. A setting changed after
analysis started can defer the new behavior to the following transition.

## Timing and levels

The duration is bounded by the buffered audio and one third of each
track's remaining length. The analysis uses 10 ms RMS blocks of stereo
PCM at 44.1 kHz. At least 150 ms below the near-silence threshold can
be trimmed on either edge. A 40 ms margin preserves attacks. The incoming
clock includes the skipped intro.

- `crossfade_beat` enables beat alignment. Autocorrelation of attacks
  estimates tempo between approximately 60 and 200 BPM. The fit requires
  four or more attacks. For similar tempos the player lines up a beat
  near the middle of the mix and limits the predicted drift. For
  conflicting tempos it shortens the overlap. If tempo is ambiguous,
  only the gain and bass curves apply. Playback speed and pitch stay
  unchanged. A rhythmic match is an estimate, especially with live drums.
- `crossfade_curve` selects `auto`, `fade`, `rise` or `linear`. Auto uses
  sine and cosine gains and adjusts their midpoint from the two RMS levels.
  Fade lowers the old song earlier. Rise brings up the new one earlier.
- `crossfade_bass` enables a complementary low-frequency transfer around
  150 Hz. Auto shifts the crossover according to the observed levels.
  A stereo-linked peak guard limits high peaks during the mix.

Each source retains its own normalization. The callback interpolates
precomputed gains and mixes before microphone ducking, headphone and
stream gains. Both outputs stay open. Old mirror frames keep their
place without advancing the new song. Pause saves the outgoing PCM,
filter state and gain progress. Seek and skip discard the overlap.
The private transition report contains downsampled levels, titles,
timing, curve and confident estimates. Luma writes no analysis file.

## Verification

Run `cargo test --locked crossfade` for the DSP, timing and queue tests.
On Windows with FFmpeg and two muted output streams, run
`cargo test --locked crossfade -- --ignored --nocapture --test-threads=1`.
The fixture uses 440 Hz in the first track's left channel and 880 Hz
in the second track's right channel. It verifies the 160 ms intro skip,
a pause during overlap, the new clock and a complete second track.
Set `CP_PLAYER_CROSSFADE_SECONDS=10` to repeat with 30-second sources,
normalization and the maximum overlap.

| Requested | Measured overlap | Time between adjacent device callbacks |
| --- | --- | --- |
| 1 s | 0.990 s | 10.09 ms |
| 10 s | 9.990 s | 10.25 ms |

These are single loopback runs. Callback spacing measures scheduling,
not acoustic latency. A live OBS recording and a remote music catalogue
were outside this fixture.
