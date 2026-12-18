# Bugs and pitfalls

## Windows displays the generic application icon on a shortcut

- **Symptom** The desktop shortcut had a generic Windows icon while the tray displayed a musical note.
- **Cause** The old note was drawn in memory for the tray. The executable contained no icon resource for Explorer to extract.
- **Fix** Embed the multi-resolution ICO during Cargo builds. The tray, Explorer and installer now share the same artwork.
- **Verification** The Windows test loads the embedded 64 px resource and checks orientation and transparency. Extract the first icon from both the portable EXE and installer when changing the artwork.

## A track suddenly advances in the middle of playback

- **Symptom** Music stops early and the next track starts. A viewer order may be marked played.
- **Cause** In 0.6.6 the first bytes from FFmpeg ruled out the "no audio" error. Any subsequent end of the PCM pipe set the completion flag. The player never checked the exit status, and a fresh stream URL was only retried for an exception after 30 minutes. Even a clean exit can carry a truncated download.
- **Fix** The Rust player drains diagnostics in parallel, checks the decoder exit status and compares actual rendered frames plus the seek offset with the expected duration. A tolerance of 0.35 to 2 seconds allows for timestamp and metadata rounding. The cache also checks FFmpeg's output duration. The same queue entry gets two retries from its rendered position with a complete cached file or refreshed URL. If playback already started and both fail, the player pauses with a notice. A manual skip still works. If no frames ever played, the ordinary failed-start and refund rules apply.
- **Verification** A simulated FFmpeg error after 0.25 seconds of a 180-second track returned success in the original player. The Rust regression test covers unsuccessful exit, short successful output, valid completion after a seek, and unknown duration. A loopback HTTP test with real FFmpeg, yt-dlp and CPAL truncates a three-second order at 0.75 seconds, checks the resumed offset, and verifies a single final reply. A separate test checks that failed retries preserve the order, next item and position.
- **Unknown duration** In 0.7.1 the player rejects unverified audio shorter than three seconds and compares a streamed ending against an independent cache download or a second metadata lookup. A loopback test sends a 0.75-second WAV with no catalogue duration and verifies that playback resumes on the same entry. If the origin delivers identical, valid truncated copies of at least three seconds with no authoritative duration, the intended length remains unknowable.

## Cached playback failed during a catalogue outage

- **Symptom** Repeating a recently cached song still required a successful yt-dlp request.
- **Cause** A fresh queue entry resolved the remote page before consulting the audio cache.
- **Fix** Each of the 12 session cache entries retains the validated file, measured duration and track metadata. Check it before resolving playback and prefetching. A disabled normalization setting skips loudness analysis. Enabling it later can analyze the existing file.
- **Verification** A local fixture caches a tone, stops the server, simulates a missing stream output, resumes from cache and checks that loudness analysis only runs once enabled.

## Stream output and refund timing

- **Symptom** A non-working virtual cable could count as a successful order. Seeking forward could spend points immediately.
- **Cause** The headphone clock doubled as the order clock, including any seek offset.
- **Fix** Count rendered frames across playback attempts. Orders using a separate output count frames consumed by that output. Missing, stalled or disconnected stream devices pause the order for manual recovery. Background playlists can still use the primary output alone.
- **Verification** Tests exercise stalled output, a missing device, seeking in both directions, the 30-second boundary, ordered cancellations and history restoration. The player cannot measure OBS volume or downstream routing.

## Twitch purchases, connection loss and account changes

- **Symptom** Slow lookups changed the order of purchases. Disconnects lost events, and failed refunds appeared successful.
- **Cause** Metadata jobs raced, the previous WebSocket was dropped early and replies were removed before acknowledgement.
- **Fix** Validate purchases in arrival order, limit outstanding orders to 128 and request a refund for overflow. Hold the old socket through the new welcome, reconcile missed redemptions after resubscribing and revalidate the token hourly. Persist decisions pending a confirmed Twitch result. Logging out clears that account's queue. Deletion checks both local and remote purchases.
- **Verification** Local Helix and WebSocket fixtures cover duplicate and missed purchases, handoff, failed replies, lost acknowledgements, account changes, revocation and reward deletion. A history test retains outstanding decisions beyond the 200 visible rows.

## Playlist writes and track identity

- **Symptom** The UI reported successful writes on a full or inaccessible disk. Reordering could play a different track. Distinct tracks sharing a path collided.
- **Cause** Save errors only reached the log, controls used stale row indexes, and URL keys discarded the full query.
- **Fix** Report errors and retry the write without replaying the edit. Refuse to overwrite an unreadable library. Prefer track URLs in commands and preserve identifying parameters and ports in normalized keys. Share Client ID normalization across load and update.
- **Verification** Store, API and web tests simulate failed writes, a later retry, a stale row, alternate hosts and query values. Background metadata work skips removed entries.

## OBS kept a stale title when the player stopped

- **Cause** The widget ignored failed state requests and trusted a numeric entry ID across process restarts.
- **Fix** Stop the video and use the normal hide animation after three consecutive failures or a request timeout. A per-process identifier resets panel and widget state on restart.
- **Verification** The web fixture checks a transient error, disconnection, restarted IDs, stale responses and saving errors.

## Music orders: YouTube streams time out without a VPN
- **Symptom:** a YouTube order resolves (title, views, likes come back), then ffmpeg never gets a byte; yt-dlp's own download shows `Read timed out` on `*.googlevideo.com`.
- **Cause:** the video CDN may be throttled/blocked while `youtube.com` pages still load.
- **Fix** FFmpeg uses a 15-second I/O timeout. Empty output is an error. The HTTP proxy setting applies to both yt-dlp and FFmpeg.

## YouTube: page and video server routed differently (split-tunnel VPN)
- **Symptom** YouTube returns no audio. FFmpeg hangs or receives a 403 from `*.googlevideo.com`.
- **Cause:** `youtube.com` and `googlevideo.com` took different network routes (one direct, one via VPN). YouTube binds stream URLs to the IP that requested the page.
- **Fix (user side):** route `youtube.com`, `youtu.be`, `googlevideo.com`, and `ytimg.com` via the same path. The player detects `googlevideo.com` timeouts and shows an explanatory notice, and strips long URLs from ffmpeg error logs.

## RuTube: likes are missing in yt-dlp, the API wants a browser User-Agent
- When yt-dlp omits likes, `music::rutube_likes` reads the positive vote count from the RuTube API with a browser User-Agent and the configured proxy.

## RuTube HLS has no CORS: the widget cannot play it directly
- The CDN sends no `Access-Control-Allow-Origin`, so direct playback in the OBS page would be blocked. `/clip` lets ffmpeg remux the stream (`-c:v copy`, fragmented mp4) and serves it from 127.0.0.1; a plain `<video src>` plays it.
- The HTTP response owns the FFmpeg child, which is killed when OBS disconnects. The remote input protocol whitelist keeps an HLS playlist from opening local files.

## Tray registration on startup with a saved token

- **Symptom** The portable executable exited before the panel could connect when a saved token selected the notification path.
- **Cause** Icon registration and the optional notification were submitted as a single shell request. Failure of that request terminated the tray loop.
- **Fix** Register the icon first with bounded retries, then send the optional notification separately.
- **Verification** The portable smoke test launches an isolated copy with a dummy saved token, exercises the HTTP API and closes its own tray window.

## Batch files must have CRLF line endings
- **Symptom:** `.bat` scripts fail in `cmd.exe` with garbled UTF-8 errors or missing label errors.
- **Cause:** LF line endings cause `cmd.exe` to misparse UTF-8 lines and labels.
- **Fix:** always save `.bat` files with CRLF endings.

## Two output devices drift apart
- The primary device paces playback and sends a copy to the second device. The mirror drops old audio above 250 ms of backlog down to 100 ms and pads silence on underrun. Only rendered source frames advance the playback clock.

## Resume after pause needs HTTP Range on the source
- Pause stops FFmpeg. Resume reopens the cached or remote audio with `-ss <pos>`. HTTP fixtures for remote seeking must support Range requests.

## Local server is reachable by any web page
- Any site open in the streamer's browser can send requests to `127.0.0.1:8735`. The server rejects a foreign Host and every POST without `X-CP-Player: 1` or with a foreign Origin.

## Installer: YouTube needs a JS runtime the user may not have
- **Symptom:** without deno/node on PATH, yt-dlp warns about missing JS runtime for YouTube extraction.
- **Fix** The build packages tools/deno.exe and the player passes its path to yt-dlp explicitly.

## Second instance must not clear the audio cache
- Rust uses unique temporary filenames for each session. A second launch cannot clear an active cache.

## Wave: peak-normalized bars sat at the top
- **Fix:** each band is centered on its own moving average (EMA 0.95 per frame, ~1.3 s): `0.45 + (dB - avg) / 10`, fast attack, release `x 0.6` per frame, below -50 dB -> 0.

## Widget: no expand after "play now" / playlist play / instant orders
- **Fix** Each decoder gets its own playback clock and levels. A command increments the generation so an old decoder cannot publish completion or timing for a new entry.

## Widget marquee: measured on `transitionend`, which a reshape cancels
- **Fix:** marquee is scheduled (`1.5 s` after entering compact/expanded, then every `max(15 s, duration / 10)` from pass end) and measures overflow on the visible layer at run time.

## Clip lags the music by 1-6 s
- `-ss` with `-c:v copy` starts at the keyframe before the seek point plus ffmpeg/browser buffering. Cover and Hidden modes do not have this lag.

## Track changes stalled after a playlist switch or a queue edit

- **Symptom** Switching playlists or moving a request while another song played could leave a long silence at the next transition.
- **Cause** Preparation picked one item after resolving the current track. Edits could leave that prediction stale, and playback ignored notifications that did not interrupt the current decoder. Orders near the front also incurred two separate lookups.
- **Fix in 0.7.2** Predict the next two positions, taking orders first and filling the remaining positions from the active playlist, including a suspended track. Refresh the prediction when the queue or library changes. Reuse an in-flight lookup when its track starts and cancel obsolete work. Imminent orders retain the stream from validation. Later requests use lightweight metadata until they approach the front.
- **Verification** Queue tests cover edits, wraparound, playlist selection and immediate requests. A loopback test reorders three new requests during playback, waits for the two predicted files, disconnects the server and starts the new first request. The session still retains at most 12 completed files. A late request may need time to resolve or buffer.

## Repeated attempts to play unavailable YouTube recordings

- **Symptom** A video blocked by a rights holder could stall the queue through repeated attempts to open the same URL.
- **Cause** All extraction errors went through the same retry path. Failed background lookups discarded the reason.
- **Fix in 0.7.2** Recognize explicit rights claims immediately. Before any audio has played, retry a temporary YouTube lookup failure once and search SoundCloud if allowed. The search examines five results, resolves up to two matching candidates and has an 18-second budget. Require matching artist and title and compare duration when available. Exclude marked previews, DRM-protected formats and mismatched versions. Apply the blacklist and enforce request limits on the alternate recording. Keep the playlist URL and use the actual media URL for the audio cache.
- **Verification** Tests exercise the WMG error, network failures, version and duration mismatches, blocked links, request limits and a single refund for an unavailable order. An isolated player test with a simulated catalogue selected the exact recording after a remix and kept the original playlist URL.
- **Limits** Removing `soundcloud.com` from allowed sites disables the fallback. A blocked link without public metadata may require the viewer to supply an artist and title. Matching uses metadata, so it cannot guarantee identical audio. Once a song has started, recovery stays on that recording.
