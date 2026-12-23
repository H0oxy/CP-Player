# Stream history and Luma Wrapped

## Automatic boundaries

Install [Luma Bridge](bugs-bridge.md) and restart OBS. The plug-in checks
`obs_frontend_streaming_active()` on the OBS UI thread. Preview, rehearsal
and recording without a broadcast leave the ledger idle. If the player
starts mid-stream, history begins with the audio it can observe. It cannot
reconstruct music played before connecting.

The original Bridge audio and canvas memory layout stays intact. A second
Windows session mapping carries a heartbeat and a per-broadcast ticket.
Bridge publishes approximately every 100 ms while Luma is connected. If
Luma closes during a broadcast, the plug-in continues checking for the
end of that broadcast without scanning scenes. A subsequent start gets
a fresh ticket, even if the player was closed between broadcasts.

The dock's `bridge.streaming` is true on air and false after a confirmed
stop. A missing, old or stale Bridge gives no known status. Collection
pauses when the status heartbeat is older than 400 ms. Reconnecting
during the same broadcast resumes its existing ledger with a new audio
baseline. Unobserved frames never get credited retroactively.

## Counting music

Each track needs at least one source frame on the selected, unmuted output.
With a separate stream output, only its consumed frames count. With a
single output, the playback device is the reference. The player cannot
detect a downstream mixer mute or whether someone heard the music.

Pauses, unfilled audio buffers and seeking add no listening time. Retries
and resumed entries extend their original row. During a crossfade the new
entry owns each mixed frame once. Test requests can contribute music time
if played on air, but do not count as paid or Twitch requests.

The report includes elapsed music time, plays, requests, paid requests,
the most frequently played artist, the most active requester and up to
five songs ranked by play count, then by time. Viewer names are display
labels. Matching labels from different providers share a ranking entry.
The dock loads one detailed track list on demand. The OBS widget receives
no report data.

In All tracks, [Play and Jam](interactions.md#viewer-controls) appear on
the cover and beside the duration, respectively. Both actions use the
player instance, broadcast ID and zero-based play index. New plays
append to the session. A missing session or index rejects the action.
The player reads the song metadata from the ledger.

Saving an event creates a personal playlist in play order with one copy
per normalized song URL. Repeating the action adds only missing tracks to
the same list. Playback, the active playlist and viewer requests stay put.
The playlist receives song metadata only.

## Recovery and privacy

`airtime.json` holds up to eight recent broadcasts. As the history passes
4,096 plays, it drops whole older broadcasts and keeps the current one
intact. `airtime.live.json` checkpoints only the active broadcast on track
changes and every 30 seconds of playback. A checkpoint is accepted only
for a matching, unfinished archive entry. The player coalesces updates
and prepares temporary snapshots off the playback path. Only the same
revision may publish a snapshot. A forced exit can lose recent progress.

Both files are local to the installation and contain track metadata and
viewer display names. They exclude amounts, redemption IDs and resolved
media streams. Read errors block overwriting damaged data. A failed
write leaves the report in memory and triggers a retry after 15 seconds.

## Verification

The dock sends a PNG blob to the local player. A 1080 × 1350 Edge test
card produced a 1,536,435 byte image. Its previous Base64 representation
exceeded the JSON validation limit. Only the binary export endpoint
accepts up to 6 MiB, checks the player and broadcast, and writes a new
file in `Wrapped`. The HTTP regression test covers a stale session and a
payload larger than the normal JSON limit.

Run `cargo test --locked --bin luma -- airtime bridge::`. Tests exercise
output timing, muted devices, interrupted and repeated tracks, inactive
OBS, stale heartbeats, plug-in upgrades, restart and ticket changes,
checkpoint recovery, retention, disk failures and one-click export.
The tests use temporary directories and simulated audio and OBS state.
