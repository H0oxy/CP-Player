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

The bottom player shares the main timeline and monitor slider. Moving them
between layouts keeps one seek gesture and one serialized volume writer.
The bottom progress bar updates every 200 ms during playback and on user
input. A hidden or paused panel stops its progress timer. The dock reads
BPM and key from the mixed row immediately before the playlist cursor,
checks the playing URL and omits the fields from public widget snapshots.

Smart mix keeps one integer per track to restore the original order.
The animation finds the first visible row by binary search and measures
at most 40 consecutive rows in each layout. Only visible rows that move
or enter the viewport animate. Scrolling cancels outstanding animations.
Hidden documents and users who prefer reduced motion skip the effect.
The dock keeps the full list for keyboard navigation. It reuses unchanged
rows and lets the browser skip offscreen layout and paint. When switching
in a narrow dock it recreates the rows so a cached single-line height
cannot displace the second line of measurements. Dragging measures each
neighbor on demand and updates only the slots it crosses.

An isolated Edge run with 1,000 synthetic songs tested six viewport widths
from 320 to 1,220 pixels at a height of 820 pixels. All 18 switches animated
only visible targets, four to sixteen per switch. Synchronous list updates
took 29 to 53 ms. The initial implementation at widths 355 and 1,220 took
133 to 214 ms. These timings exclude audio analysis, network transfer and
the 280 ms animation. The test used placeholder covers.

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
atomic replacement per file. Settings keep their indentation.

### Playlist files and migration

The original file was read once at startup but a position change rewrote
every track. Format 2 keeps the active and liked IDs, playlist order,
file names and positions in `playlists.json`. The `Playlists` directory
contains a JSON file for each playlist with its ID, original display name,
optional source, tracks and the original order while Smart mix is on.
Copy the index and directory together. Older
builds cannot read this format.

Loading an inline library prepares the new files, flushes their contents
and publishes the index last. Invalid Windows filename characters are
replaced and conflicting names get a numeric suffix. Existing unrelated
files are never adopted or replaced. Each changed playlist is written
under a free name before the index is replaced. This can change the
numeric suffix even when the display name stays the same. Retire the old
files only after publishing the new index. Failed writes clean up the
new batch and leave the old order and position together. Tests block
index replacement, reload the library, then retry and check the same
selected song. A missing, mismatched or unreadable indexed playlist
blocks saving. Repair the file and restart.
A crash before index replacement leaves the original library authoritative
and may leave unreferenced files.

Only changed playlists need a new track array on disk. Position-only
updates prepare zero playlist writes. The in-memory library still loads
all tracks at startup. An isolated migration of eight playlists and 2,336
tracks preserved the full track values and order, names, sources, IDs,
positions, active and liked playlists. Position snapshots dropped from
775,214 to 784 serialized bytes. This excludes filesystem overhead.
Set `LUMA_TEST_LEGACY_LIBRARY` to an inline library path and run the
ignored `migrate_private_library_in_an_isolated_directory` test to repeat
on a temporary copy.

### Earlier compact JSON measurements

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
