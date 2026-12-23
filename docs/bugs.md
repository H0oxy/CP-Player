# Bugs and pitfalls

[Memory, audio cache and disk activity](resource-usage.md)

[Luma reliability checks and import measurements](audit-fixes-luma.md)

[Paid requests, reconnects and duplicates](donations.md)

[Dock settings and music providers](bugs-settings.md)

[Auto used a second player and stopped after the overlap](crossfade-preview.md#auto-and-playback)

[OBS Bridge and audio](bugs-bridge.md)

[Crossfade](crossfade.md) · [Playlist marks and vocal entrances](crossfade-auto.md) · [BPM and keys](harmonic.md) · [Ducking](ducking.md) · [Viewer controls](interactions.md) · [Stream history](airtime.md)

[OBS canvas placement](bugs-obs-canvas.md)

[Widget transitions and seeking](bugs-widgets-082.md)

[Widget motion and request removal](bugs-settings.md#removed-requests-and-widget-motion)

[0.8.12 automatic clip selection](bugs-0.8.12.md)

[0.8.11 compact island backdrop](bugs-0.8.11.md)

[0.8.10 dock gallery and settings](bugs-0.8.10.md)

[0.8.9 playback and visualizer](bugs-0.8.9.md)

[0.8.8 track changes and visualizer](bugs-0.8.8.md)

[0.8.7 playback, Twitch and lighting](bugs-0.8.7.md)

[0.8.6 dock and widget](bugs-0.8.6.md)

[0.8.5 widget fixes](bugs-0.8.5.md)

[0.8.4 dock fixes](bugs-0.8.4.md)

[0.8.3 order and playlist fixes](bugs-0.8.3.md)

## Music lights and the melody bar lag behind attacks

- **Symptom** The light could peak well after the bar. Some sharp melody notes took over 150 ms to reach 80% height.
- **Cause** A rise split between updates could miss the single-frame attack threshold. CSS added separate 65 and 80 ms transitions.
- **Fix** Send levels every 17 ms, detect rises across updates and give both center bars and the lights the same 18 ms transition. Keep gradual decay.
- **Verification** The web test covers split attacks, release, pause and session reset in both layouts. See [output and browser measurements](latency.md#widget-synchronization-in-081).

## First plays have inconsistent volume

- **Symptom** Uncached songs could start much louder or quieter than previously downloaded tracks.
- **Cause** A missing loudness measurement and a measured correction of zero both returned zero. The first play bypassed leveling.
- **Fix** Keep a measured correction, including zero, for the entire track. Otherwise use a running K-weighted estimate before splitting the two outputs when normalization is enabled. Keep its state through interruptions and seeks.
- **Verification** Tests exercise both outputs, silence, peaks, the disabled path and recovery. FFmpeg measured a 0.2 LU difference between two initially 16 LU apart versions of the same mix. See [measurements](latency.md#playback-and-first-play-loudness-in-080).

## Artwork can wash out the timer or dim the music wave

- **Symptom** On the White Album the artist and time were hard to read. Dark covers produced dull bars. A late image could also arrive after a new track started.
- **Cause** One background opacity and an unrestricted highlight brightness did not cover the range of real artwork. Loading images and sampling colors finish asynchronously.
- **Fix** Dim the blurred backdrop according to the average brightness, lift dark accents and ignore stale results. Use the default tint when the browser prevents pixel access. A slow or missing image falls back to the note.
- **Verification** Checked five real covers in both layouts in Edge, including bright white, saturated green, dark red and a cross-origin image with restricted pixels. The web tests cover late responses and independent switches for transitions and glow.

## The music wave loses a sustained accent to small fluctuations

- **Symptom** The tallest bar moved back and forth during sustained notes. In one 58-frame passage of Gravity the fourth bar led for only 21 frames.
- **Cause** The widget boosted whichever central band had the larger instantaneous normalized level. Quick attacks also lifted quiet overtones along with a louder instrument.
- **Fix** Track midrange contrast with a slower release, let strong peaks override it and weight the attack of upper bands by their level relative to the loudest band. Reset the preference when the track changes. The wave now also samples highlights from the current cover and discards late results from previous covers.
- **Verification** The web tests check small fluctuations followed by a loud kick at both 33 and 66 ms intervals, session reset and out-of-order artwork loads. The same fourth bar now leads for 53 frames. In both layouts, all six bars measured 4, 5, 6 and 8 physical pixels respectively at 100%, 125%, 150% and 200% in Edge. See [measurements and limitations](latency.md#sustained-music-accents-in-077).

## Launcher name after upgrade

Setup and ZIP builds still used the old filename. Cargo, Setup and Portable now share `luma.exe`. Check the packaged launch, shortcut targets and settings after [upgrading](localization.md#upgrade-compatibility).

## Windows displays the generic application icon on a shortcut

- **Symptom** The desktop shortcut had a generic Windows icon while the tray displayed a musical note.
- **Cause** The old note was drawn in memory for the tray. The executable contained no icon resource for Explorer to extract.
- **Fix** Embed the multi-resolution ICO during Cargo builds. The tray, Explorer and installer now share the same artwork.
- **Verification** The Windows test loads the embedded 64 px resource and checks orientation and transparency. Extract the first icon from both the portable EXE and installer when changing the artwork.

## A track suddenly advances in the middle of playback

- **Symptom** Music stops early and the next track starts. A viewer order may be marked played.
- **Cause** In 0.6.6 the first bytes from FFmpeg ruled out the "no audio" error. Any subsequent end of the PCM pipe set the completion flag. The player never checked the exit status, and a fresh stream URL was only retried for an exception after 30 minutes. Even a clean exit can carry a truncated download.
- **Fix** The Rust player drains diagnostics in parallel, checks the decoder exit status and compares actual rendered frames plus the seek offset with the expected duration. A tolerance of 0.35 to 2 seconds allows for timestamp and metadata rounding. The cache also checks FFmpeg's output duration. Retry from the rendered position with a complete cached file or a refreshed URL. After two short retries, a recognized network outage on an interrupted entry triggers waits of 2, 4, 8 and then 15 seconds between attempts. Other persistent failures pause the entry with a notice. A manual skip still works. If no frames ever played, the ordinary failed-start and refund rules apply.
- **Outage test** A loopback server cut the stream after 0.750 seconds, rejected the cache request and both fast retries with HTTP 503, then recovered. Playback resumed at 0.750 seconds and the order received a single final reply.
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
- Any site open in the streamer's browser can send requests to `127.0.0.1:8735`. The server rejects a foreign Host and every POST with a foreign Origin. Writes require `X-Luma: 1` or the earlier client header.

## Installer: YouTube needs a JS runtime the user may not have
- **Symptom:** without deno/node on PATH, yt-dlp warns about missing JS runtime for YouTube extraction.
- **Fix** The build packages tools/deno.exe and the player passes its path to yt-dlp explicitly.

## Second instance must not clear the audio cache
- Rust uses unique temporary filenames for each session. A second launch cannot clear an active cache.

## Music accents split into disconnected peaks
- **Symptom** In 0.7.5 adjacent bars frequently moved in opposite directions and the bass peak dominated the middle.
- **Cause** Emphasizing differences between every neighboring pair exaggerated small changes in the spectrum. Five independent bars left no room for a peak to move between two central bars.
- **Fix in 0.7.6** Use six bars with linked neighbors and separate attack times for bass and other frequencies. Preserve the existing five audio measurements, update cadence and 4 px widths. Quiet input decays to dots.
- **Verification** The web tests use the actual bar count in both layouts and cover bass hits, midrange changes, high frequencies, invalid samples, silence, pause and session changes. [Rendered motion and response times](latency.md#music-wave-in-076) were compared in Edge.

## Widget bars had uneven widths
- **Symptom** The 0.7.4 compact and expanded widgets showed alternating 3 and 4 pixel bars at 100% display scale.
- **Cause** A 3.5 px width and 3 px gap placed alternating edges between device pixels.
- **Fix** Give each bar a fixed 4 px width, 4 px minimum height and 2 px gap. Only its height animates.
- **Verification** Pixel counts across the center line of both layouts in Edge at 100%, 125%, 150% and 200% were uniformly 4, 5, 6 and 8 pixels respectively.

## Widget bars stayed near full height on loud passages
- **Symptom** In 0.7.4 the bars often moved together, hit the top after quiet passages and lost detail on softer notes.
- **Cause** Adding the channels could cancel stereo content. The five Haar bands overlapped, and a fixed 10 dB display range around a moving average clipped large changes. Silence pulled the average down.
- **Fix in 0.7.5** Measure stereo power in five frequency ranges with a 2,048-sample Hann window. Compute the FFT outside the audio and engine locks. Send levels at about 30 Hz over SSE. Each bar learns its own range, responds immediately to a rising note and falls with a 95 ms time constant. A final display adjustment emphasizes differences between neighbors, tapering near both height limits. Silence and pause settle to dots. Playback samples and output gain are unchanged.
- **Verification** Tests cover tones in both stereo phases, muted output, isolated drum hits, silence and session changes. [Browser measurements](latency.md#widget-bars-in-075) cover pulse response and the distribution of heights on a music fixture.

## Widget: no expand after "play now" / playlist play / instant orders
- **Fix** Each decoder gets its own playback clock and levels. A command increments the generation so an old decoder cannot publish completion or timing for a new entry.

## Widget marquee: measured on `transitionend`, which a reshape cancels
- **Fix:** marquee is scheduled (`1.5 s` after entering compact/expanded, then every `max(15 s, duration / 10)` from pass end) and measures overflow on the visible layer at run time.

## Clip lags the music by 1-6 s

See [clip sync, bars and request credits](bugs-clip-sync.md).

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

## 0.7.3 audit follow-up

Numbers below refer to the December 20 audit of commit `6675d74`. See [Local latency measurements](latency.md) for timings, test conditions and limits.

### Decisions lost during disk failures and shutdown (1, 41, 42)

- **Symptom** A restart could refund a played song. Closing the player during validation could send a cancellation with no history entry. Deleted rewards could leave retries running forever.
- **Cause** An unreadable history looked empty, writes were best effort, and only queued songs had a decision record.
- **Fix** Pause Twitch recovery until history is readable. If replacing `history.json` fails, save the latest snapshot to `history.pending.json` and retry every three seconds and at shutdown. The rescue file takes precedence until the primary file is current. If both writes fail, keep the player open until the warning clears. Record in-flight cancellations before sending them. Report an unconfirmed outcome only after a separate reward lookup confirms the reward is gone.
- **Verification** Tests block the primary path, restart, restore the decision, recover the original path and check malformed JSON. Helix fixtures exercise shutdown mid-validation and two redemption 404s with and without a surviving reward.

### Twitch sign-in, reward ownership and reconnects (2, 10, 14, 19, 35, 36, 38–40)

- **Symptom** Sign-in could be lost, rewards could be orphaned or left disabled, and canceled or out-of-order requests could play after a reconnect.
- **Cause** Local persistence followed remote mutations. Startup treated temporary failures as permanent, only add events were observed, and timestamps were compared as text.
- **Fix** Store Twitch credentials in Windows Credential Manager for the current Windows user and installation path. Moving the folder can require a new login. Delete legacy token JSON only after writing and verifying the new credential. Retry dirty credentials, temporary login failures and failed reward ID writes without creating another reward. The Twitch tab offers a save retry and lists unlinked manageable rewards. Check ambiguous reward deletion outcomes and restore the original enabled state when necessary.
- **Fix** Subscribe to both redemption events. Read the socket during the parallel Helix scan, deduplicate by redemption ID, merge by parsed RFC 3339 time, and recheck existing reservations. A canceled order leaves validation, the queue or playback. An already fulfilled order can play but cannot trigger a refund. Isolate timeouts and retry partial scans.
- **Verification** Local OAuth, WebSocket and Helix tests cover a 503, token rotation, failed credential writes, interrupted reward operations, out-of-order updates, cancellation, missing rewards and receipt before a stalled scan finishes. Unit tests use a private credential store.

### Controls, imports and stale responses (4–6, 12, 16, 20–24)

- **Symptom** A stale action could ban or move the wrong song. Slow requests could change the visible playlist, history or volume. Empty imports could mutate a personal list.
- **Cause** Requests used positions or implicit current state. Unknown hosts shared overly broad URL aliases. Settings with incorrect JSON types reached the UI.
- **Fix** Bind current controls to the player instance and entry ID, snapshot seek identity at pointer-down and identify both drag endpoints. Serialize each slider's writes. Ignore old history responses, retain navigation during import and select the new playlist by its returned ID. Check a 501st entry to flag truncation, and return early when no entries survive. Repair known setting types independently. Preserve scheme, path, query order and fragment on arbitrary hosts.
- **Verification** Rust and Node fixtures cover concurrent row changes, delayed and reversed responses, empty and blocked imports, unknown-host URLs and old settings.

### Delays, incorrect source selection and interrupted songs (7, 9, 13, 15, 18, 25–34)

- **Symptom** A request could silence the playlist while still buffering, overtake another request or spend points after a seek. Playback could restart with the wrong gain, position, proxy or stream.
- **Cause** Immediate switching preceded the first PCM frame. Queue position, rendered frames and stream cursor were conflated. Background downloads and validation shared scarce resources.
- **Fix** Run two ordered validations with a 25-second budget per active check. Limit background extraction to two of three yt-dlp slots. Promote a waiting preload when it becomes current. Recheck policy at insertion and discard obsolete signed streams after a route change. Retry temporary alternate-site failures at playback. Prefer explicit audio codecs.
- **Fix** Keep the background playing while the head request prepares a decoder. Reuse its first frames and process on handoff, rechecking priority after pause. Track gain, resume position, rendered frames and forward seeks separately. Clamp cached seeks to measured duration. Keep playlist failure streaks separate. Wait for device timestamps to pass the final frame on each output.
- **Fix** Start the current download after initial output. Keep at most 12 completed files, 128 MiB per file and 512 MiB total, including partial downloads and files pinned by playback. Reuse an eligible verified repeat for up to five minutes after the metadata check, subject to current rules. A dedicated audio URL requires an allowed host, a decoded frame and a finite duration. Reject FFmpeg bitrate estimates on the fast path. For example, two seconds of Ogg silence were estimated as 0.02 seconds without HTTP Range support.
- **Verification** Muted loopback tests cover playback while waiting for HTTP, a failed first request, cache playback offline, late gain analysis, short streams, interrupted orders and queue edits. Buffer tests cover mirror lag and final timestamps. Additional fixtures check cache eviction, WAV, MP3, FLAC, Ogg, Opus, HTML disguised as audio and redirects. A simulated SoundCloud timeout followed by a successful lookup recovered the song.

### OBS cards, clips and levels (3, 17, 37)

- **Symptom** A second order could overwrite the first card. A failed video or level request could leave the widget stuck.
- **Cause** Polling exposed only the last accepted song. Media errors and level request deadlines were missing.
- **Fix** Use `/api/orders` with stable IDs and 256 events for replay. Twitch now skips the static checking card by keeping the initial query internal. Show the queued track on acceptance or a generic decline. Replace the current card for the same order and queue other cards. Fall back to the cover on playback failure and time out stalled level requests.
- **Verification** Server tests cover cursor replay and data filtering. Node tests use the embedded scripts. An Edge fixture exercised EventSource, the visibility callback and paired notifications.

### Occupied port and inconsistent Windows bundles (8, 11)

- **Symptom** A second launch could open another program's page. Builds could silently use different tools.
- **Cause** The player trusted any process on its port and packaging accepted whatever FFmpeg and Deno appeared first.
- **Fix** Verify the local identity endpoint without following redirects. Report a port conflict when identity cannot be verified. The packager now also checks the SHA-256 digests of Gyan FFmpeg 9.0.2 essentials and Deno 2.9.8 x64. Use the exact executables under `build/rust-tools` or on PATH.
- **Verification** A loopback test distinguishes the player from another HTTP service. The Windows build produced both distributions and the extracted ZIP passed the portable playback test.

## 0.7.4 track transitions

- **Symptom** Even a cached song left a gap after a skip or a normal ending. A slow response could add most of its startup time to the gap. Track titles on the panel and in the widget lagged behind the sound.
- **Cause** The queue predicted upcoming files but launched the decoder at selection. Each track waited for device timestamps and closed its own streams. Direct files were opened for inspection and then again for playback. Browsers waited for their next state poll. The player also recompiled the blacklist patterns at every policy check.
- **Fix** Prepare a single decoder for the predicted next file. If the file is unavailable, start the resolved remote stream when the current decoder reaches EOF and up to two seconds of PCM are still playing. A different file, position, gain or remote stream invalidates the prediction. Recheck policy on activation. No speculative decoder advances a playlist or answers a redemption.
- **Fix** Transfer a healthy pair of CPAL streams to the next playback in the same engine. The device continues playing submitted frames. A normal ending waits for both output queues to consume the source frames. Each playback has separate buffers, positions and order counters. Release idle devices after three seconds. A failed, stale or changed route requires a fresh open.
- **Fix** A direct file on an allowed host can continue from its probe for up to one second on an unfiltered start at offset zero. Use sequential HTTP for the initial WAV read. Retain normal seeking on resume. Merge simultaneous identical catalogue checks. A repeat can use a matching eligible signed stream for 30 seconds on the same route while the cache is incomplete. Keep the five-minute limit for completed files. Each order still has its own queue position, final policy check and redemption decision. Reuse compiled rules while their source patterns match.
- **Fix** The panel subscribes to `/api/updates`. The widget receives state, levels and order notices on `/api/orders?updates=true`. Clock refreshes and fallback polling handle stale or lost connections.
- **Verification** See [Track transition measurements](latency.md#track-transitions-in-074). Tests cover two device clocks, direction changes in the queue, late gain measurements, a stalled cache request, release after idle, rejection of a stale response and independent decisions after a shared lookup.
