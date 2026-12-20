# CP Player 0.8.3 fixes

Numbers refer to the audit of 0.8.2 at `a9629bb`. The [latency notes](latency.md) give the measurement conditions.

## Settings and playlists

- **Unreadable settings (1).** A locked file looked like a new installation. A later slider change or exit could overwrite the original with defaults. Create defaults only for a missing file. Stop startup with an error on read or parse failure. Windows exclusive-open and broken JSON tests check that the original bytes survive.
- **Unloaded forms (2).** Saving before the settings request completed could replace existing values. Disable the fields and Save button until a valid response arrives, allow retry and ignore superseded replies. Only post a changed Twitch client ID. Tests simulate delayed, failed and reordered responses.
- **Wrong playlist deletion (4).** Confirmation belonged to a timer shared by every list. Bind it to the playlist ID and player instance, clear it on navigation, and ignore old expiry callbacks. Panel and server tests switch lists and restart between clicks.
- **Stale history hearts (9).** A library edit changed membership without changing the history revision. Return both revisions, refresh on either change and check the displayed library revision before toggling. Tests simulate a concurrent change and a stale panel.
- **Playback waiting on disk (10).** A position change serialized the entire library under the engine lock. Mark it dirty, snapshot shared track arrays once per second and prepare the file off the playback path. Only publish the same revision. Explicit edits still save immediately. Tests cover coalescing, a concurrent rename, an obsolete snapshot and exit. A forced kill can lose the latest position since the last successful write.

## Playback and Twitch

- **Incomplete output (3).** Decoder completion could count a short play even if the second output dropped most of it. Below 30 seconds, require actual output through the source cursor within 50 ms. The callback test refunds 7.75 seconds delivered from 31 seconds, accepts two full seconds and checks a gap across pause and resume.
- **Missing status after reconnect (5).** An exact Helix lookup could omit a live purchase. Retry reconciliation for unresolved reservations while ignoring unrelated history. The local API fixture returns an empty result and then a cancellation.
- **Late playback limits (6).** A resolved recording could have a longer duration or fail a new site or popularity limit. Check the recording and current policy before first output and before interrupting the playlist. Restore missing verified counts only for the same recording. Tests cover a measured duration, a real zero, a different recording, resumed playback and a tightened limit.
- **Duplicate requester data (13).** Validation carried a second copy of the viewer name. Keep the name on the original reservation. Tests check attribution and independent answers when two requests share a lookup.

## Catalogue and widget

- **Duplicate extraction (7).** Adding a search hit ran the extractor again. Reuse up to eight five-item result sets for five minutes. Require the exact URL, search ID, site settings and proxy. Reapply the blacklist, filter duplicates and fill missing duration in the background. Tests cover expiry, eviction, changed settings and forged client metadata.
- **Concurrent notifications (8).** A fixed 1.8-second hold per card built up a long delay. A waiting order now shortens the current hold to 900 ms measured from its start. The next cover rolls in without closing the island. The cover transition setting and reduced motion preference disable the roll. Updates to a visible order replace its status in place.
- **Large bursts (8).** Show up to three cards. When the third slot is shared, count additional orders by ID and update totals for accepted, pending and rejected requests. Only accepted covers are eligible. No group generates a fictitious acknowledgement. Playback and billing remain per order. The server retains 256 events for reconnects. Node tests use 3, 4, 10 and 128 orders, including late decisions. The server test replays 128 pairs of events.
- **Stale track text (11).** An unchanged playback ID prevented corrected metadata from reaching the widget. Refresh text without restarting the expansion timer. The web test verifies timing and identity.
- **URL-based titles (12).** A fallback title could expose query or fragment data. Extract only the final path component for both direct and catalogue sources. Tests preserve explicit titles and the original playback URL.
