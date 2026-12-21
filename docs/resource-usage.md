# Memory, audio cache and disk activity

## Artwork and hidden panels

Browsing playlists could evict all prepared covers and keep twelve full
decoded images per browser source. Reserve the playing track and up to
five upcoming covers. Drop references to cold decoded blob images on a
state update. Keep up to twelve reusable URLs, revoke evicted blobs and
skip stale downloads before decoding. Switching the widget off releases
its warm set.

Closing the playlist editor now drops its rows and images. Reopening it
uses the loaded library if its revision is current. The dock uses the
state-only stream outside the visible player and gallery, so its hidden
meter no longer asks the server for spectrum updates every 17 ms.

In the Node fixture, one playing song, five upcoming songs, 24 other
covers and a second state update produced 30 fetch calls instead of 36.
The cache retained six decoded image references instead of twelve and zero
after an empty state. These counts do not measure browser process memory.

## Playback and file writes

FFmpeg created a filter worker pool for each prepared audio process.
Use one filter thread for stereo processing and gain measurement. In a
local five-run check with FFmpeg 9.0.2 and a 48 kHz Opus fixture, a parked
decoder used 9 threads instead of 24. Median private memory fell by
624 KiB per process. Decoded PCM matched byte for byte at 0, −2 and +2 dB.

Short reads from FFmpeg used to schedule a file operation for every
fragment. Fill the existing 64 KiB buffer and write the final partial
block at EOF. The regression test reproduces 33 reads and three blocks
with a 19-byte tail. A 180-second synthetic Opus copy yielded 182 pipe
reads and 53 blocks for 3,433,509 bytes. These are application writes,
independent of the filesystem's physical write behavior.

Evict the oldest unused file first so an active copy remains discoverable
for seeks. The twelve-file index and byte limits still apply. Tests hold
active references across eviction and verify that pinned bytes remain
charged until the final reader releases them.

## Library and history

History and imports used to retain a normalized key for every saved song.
Index only the requested keys and stop scanning once all are found.
Duplicate-only imports preserve the shared track array. The library API
shares those arrays until serialization outside the engine lock. State
and history responses take ownership of their completed JSON arrays.

Playlists, history, rescue history and loudness data use compact JSON with
the same schema and atomic replacement. Settings keep their indentation.

A local debug comparison used 10,000 synthetic YouTube tracks, 128 queue
entries and 200 history matches at the beginning of the playlist. Times
are medians of three runs of 100 snapshots or five history calls each.

| Metric | Before | After |
| --- | ---: | ---: |
| Engine snapshot | 809 µs | 411 µs |
| History with early matches | 54.85 ms | 2.05 ms |
| Playlist file | 2,489,036 bytes | 1,708,971 bytes |
| History file | 48,782 bytes | 39,181 bytes |

Missing songs can still require a full scan. These measurements exclude
network and device latency. Regression tests check alias matching, privacy
of pending decisions, reloads and unchanged playlist revisions.

### Short retention check

An isolated debug process exercised the Axum router with a 10,000-track
library. Each of six rounds read 1,000 state responses, 200 history
responses and 50 full library responses. Each round consumed the response
bodies before sampling. The shared track array returned to one owner after
every round. Windows reported 13,295,616 private bytes and 135 handles at
all six checkpoints. Working set grew from 24,756,224 to 24,793,088 bytes
in the second round and stayed there. This check covers 7,500 in-process
requests. It excludes playback, OBS and long sessions.
