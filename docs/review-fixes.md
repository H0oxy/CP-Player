# Post-review fixes

This report summarizes the fixes verified in CP Player 0.7.1 after the Rust implementation was reviewed. It groups related changes by their effect on playback, Twitch requests and saved data. It is based on the implemented code, regression tests and [documented bugs](bugs.md). The original audit report and its finding identifiers are not stored in this repository, so the entries below do not claim a one-to-one mapping to audit findings.

## Playback and audio

1. **Interrupted streams no longer automatically finish a track.** The player checks FFmpeg's exit status, drains diagnostics and compares rendered audio with the expected duration. A successful decoder exit alone cannot establish that the track finished. A failed stream gets two recovery attempts from the rendered position. If both attempts fail after playback started, the player pauses and preserves the current order and the next queue entry.

2. **Tracks without catalogue duration get additional verification.** Unverified audio shorter than three seconds is rejected. For longer streams, the player compares the ending with an independent cache download or another metadata lookup before accepting completion.

3. **Order timing follows audio delivered to the configured output.** Seeking forward cannot immediately spend a viewer's points. The refund threshold counts rendered frames across playback attempts. When a separate stream output is configured, its consumed frames determine the order clock. A missing, stalled or disconnected output pauses the order.

4. **Playback commands invalidate old decoder results.** Pause, seek, skip and playlist changes advance the playback generation. A previous decoder cannot finish a newer track or overwrite its position and audio levels. Background music interrupted by an immediate order retains its resume position.

5. **Cached tracks work during a catalogue outage.** Playback and prefetching consult validated session cache entries before resolving the remote page. Entries retain their metadata and measured duration. Active playback and background preparation share a pending stream lookup. Loudness analysis is skipped when normalization is disabled and can run later against the cached file.

6. **Independent audio outputs tolerate clock drift.** The secondary output bounds its backlog and pads underruns with silence. Dropping stale mirror audio does not discard primary-output frames. Split frames and inserted silence cannot advance the playback clock as if real audio had played. Normalization limits gain and protects peaks.

Relevant implementation lives in [audio.rs](../src/audio.rs), [media.rs](../src/media.rs) and [engine.rs](../src/engine.rs). Regression coverage includes interrupted streams with and without duration metadata, failed recovery preserving the queue, offline cached playback, seeking and the refund boundary, device failures, output drift and normalization.

## Twitch orders and account state

7. **Slow metadata lookups preserve purchase order.** Purchases are validated in arrival order. Reconnected and missed purchases are reconciled without enqueueing the same purchase twice. Pending orders are bounded to 128 and overflow requests are scheduled for cancellation.

8. **Replies remain pending until Twitch confirms them.** Failed refunds and fulfillment requests survive retries and restarts. A lost response is reconciled by redemption ID. History rotation preserves unconfirmed decisions beyond the 200 visible entries.

9. **EventSub reconnection and token failures have separate recovery paths.** The old connection remains available through the replacement connection's welcome. Missed purchases are reconciled after subscriptions are restored. Token revalidation distinguishes revoked access from temporary network failures.

10. **Account changes and reward deletion respect ownership.** Logout drains the old account's orders. Client ID changes reset the relevant authentication state. Switching channels preserves reward IDs belonging to other accounts. The player manages its own rewards and checks remote purchases before deleting a reward.

Relevant implementation lives in [twitch.rs](../src/twitch.rs), [the Twitch modules](../src/twitch/) and [engine.rs](../src/engine.rs). Local Helix and EventSub fixtures cover failed refunds, lost acknowledgements, duplicate and missed purchases, backlog limits, revoked access, account changes and reward ownership.

## Persistence and playlist identity

11. **Failed saves are visible and retryable.** Storage and permission errors reach the panel. Retrying persistence does not replay the user's edit. An unreadable playlist library is protected from being overwritten, and invalid input is backed up before defaults are initialized.

12. **Playlist commands identify the intended track after edits.** Play and reorder commands use track URLs instead of stale row indexes. The next-item position follows edits and restarts. Background metadata work does not recreate removed entries or replace a personal playlist.

13. **URL normalization preserves track identity.** Identifying query parameters and ports remain part of the track key while referral parameters are excluded. Distinct tracks sharing a path no longer collapse into one entry. Client ID normalization is shared between loading and updating settings.

Relevant implementation lives in [store.rs](../src/store.rs), [server.rs](../src/server.rs) and [panel.html](../web/panel.html). Store, API and browser fixtures cover failed writes, explicit retries, corrupted libraries, stale rows, query parameters, ports and background metadata updates.

## Widget, panel and local API

14. **The OBS widget recovers from disconnection and player restarts.** Transient failures are tolerated. After three consecutive failed state requests or a request timeout, the widget stops its video and hides through its existing animation. A per-process identifier prevents reused queue IDs from retaining an old track after restart.

15. **Late panel responses cannot overwrite newer state.** Older polling responses are ignored. Save and reward errors remain visible, and dragging a volume slider sends the final selected value once. The existing widget appearance and transitions remain embedded in the Rust executable.

16. **Local requests and remote media have stricter boundaries.** The server binds to loopback, validates Host and rejects writes without the expected header or with a foreign Origin. Music URL and redirect restrictions are checked. FFmpeg's remote protocol whitelist prevents an HLS playlist from opening local files, and clip processes stop when their HTTP response is dropped.

Relevant implementation lives in [server.rs](../src/server.rs), [music.rs](../src/music.rs), [media.rs](../src/media.rs), [panel.html](../web/panel.html) and [widget.html](../web/widget.html). [Browser tests](../tests/web.test.cjs) cover disconnection, restarted IDs, stale responses, reordered tracks, write failures and volume drags. Rust tests cover local API request validation and media restrictions.

## Windows packaging

17. **The packaged application starts reliably with bundled tools.** Tray registration uses bounded retries and submits the optional notification separately, fixing an exit path when saved credentials existed. Portable smoke testing launches an isolated extracted copy with bundled yt-dlp, FFmpeg and Deno. Batch files use CRLF, and the installer includes Deno so playback does not depend on a system JavaScript runtime.

The [portable integration test](../tests/portable.rs) checks startup, the local HTTP API, the offline guide and bundled tools. Packaging explicitly selects distribution files so a used player's settings and tokens do not enter the ZIP. Release builds also remap local profile and checkout paths in compiler diagnostics.

## Verification and limits

Before the 0.7.1 release, 48 Rust unit and integration tests and one Portable packaging test passed with ignored Windows tests included. Four browser regression tests also passed. Formatting and Clippy checks passed. See [development.md](development.md) for the commands and desktop prerequisites.

The stronger playback checks do not establish an intended duration when an origin repeatedly delivers the same valid, truncated file of at least three seconds and no authoritative duration exists. The player cannot measure OBS volume or verify downstream audio routing. Video clips can lag audio because of keyframe seeking and buffering.

Twitch tests use local fixtures. A live Twitch broadcast and installation on a clean Windows machine were not verified. These fixes improve recovery from interruptions, but cannot eliminate unavailable media, network restrictions or external service failures.

The new icon, offline guide, README screenshots and presentation GIFs were additional delivery work. They are separate from the behavioral review fixes summarized above.
