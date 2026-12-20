# YouTube startup, playback recovery and music visualization in 0.8.9

## A cold queue left later songs unprepared

**Symptom** The first skip could work while later songs still needed several seconds. A pasted YouTube watch link with a mix parameter triggered a catalogue lookup and another lookup at playback.

**Cause** Two downloads and two background lookups shared the work for up to five songs. An obsolete promoted job could retain a slot. The Windows helper unpacked its runtime on every launch.

**Fix** Resolve and download up to the configured three to five songs concurrently. Reserve capacity for a manual selection or a priority request. Give the first cold YouTube lookup a head start. A click bypasses the stagger. Cancel superseded work without consuming an order. Keep speculative remote decoder opens limited to two. Retry temporary background failures after 1, 5, 20 and 60 seconds while the song remains wanted. A clean short response gets a second attempt. An expired YouTube media URL can be refreshed once for the same recording.

The dock reuses saved metadata for a matching video ID. An eligible recent recording can also reuse the stream or verified file. For a new imminent video, resolve metadata and streams together. Apply the stop list again at insertion. Playlist imports, expired search selections and Twitch validation keep their separate rules. Try direct formats first, with a full lookup inside the same 18-second budget for a missing format or clip. Keep playable audio on a temporary manifest failure.

If an approved YouTube stream still has no decoded audio after 750 ms, start its normal full-file download early. The first usable source wins. An existing job for the same recording is reused. Other services and quick starts keep their previous behavior. In the loopback test `stalled_youtube_order_starts_its_own_backup` a new priority order had to wait for the full four-second server delay before this fix. Preparing the order took 4.05 s before and 0.84 s after. This test begins with an already resolved stream URL.

**Why keep yt-dlp** Reading the six public watch pages directly returned matching metadata in 1.25 to 1.33 seconds each. None of the responses exposed a ready-to-play audio or combined media URL to that client. This was a metadata experiment, so it provides no evidence of a faster independent audio player. Retain the existing extractor for YouTube and the existing direct path for ordinary audio files.

**Windows packaging** Use the [official Windows folder build of yt-dlp 2026.12.12](https://github.com/yt-dlp/yt-dlp/releases/tag/2026.12.12). For an offline build place the pinned archive in `build/rust-tools/yt-dlp_2026.12.12_win.zip`. The build verifies its SHA-256 digest and uses its member list for both distributions. Keep `tools/_internal` beside `tools/yt-dlp.exe` when updating a portable installation. This replaces the single-file helper layout used through 0.8.8.

**Controlled verification** The first two comparisons use five trials each. The command-to-output rows use 25 transitions each. Tests use muted Windows audio and real FFmpeg.

| Median | 0.8.8 | 0.8.9 |
| --- | ---: | ---: |
| Five completed loopback transfers | 1800 ms | 764 ms |
| Five concurrent bundled yt-dlp version queries | 1628 ms | 397 ms |
| Five successive Next commands on prepared streams | 9.94 ms | 9.52 ms |
| Five successive Next commands with cached files | 9.93 ms | 9.65 ms |

Run the ignored `five_cold_copies` test with a 160 ms probe and 450 ms download delay. Peak concurrent transfers rose from two to five. For the switch tests use `CP_PLAYER_SWITCH_SAMPLES=5` and run each ignored switching test separately. The [0.8.8 measurements](bugs-0.8.8.md) used the same callback method. Clicking Next 80 ms into a cold start with a 220 ms HTTP response still took 154 ms to reach the next output. The old track kept playing. Callback spacing was about 10 ms.

**Live verification** Two isolated portable builds used the same six saved YouTube video links from a mix, normalization enabled and empty caches. The public mix URL by itself returned only its seed without an account. Each switch was timed from the local command to the first playing state for the requested entry, followed by a check for actual spectrum frames. These are individual runs under changing network conditions.

- In 0.8.8 two upcoming files had completed loudness analysis by 80 seconds. Two commands took under 10 ms and the other three took 6.42 to 10.65 seconds. The median for all five was 6.42 s.
- In 0.8.9 all five upcoming files and the current file finished analysis by 13.41 seconds. A local test request for a cached song interrupted the playlist in 6.2 ms. The return took 9.8 ms. Five Next commands took 8.6, 8.2, 7.8, 9.3 and 7.6 ms for a median of 8.2 ms.
- The first track started 15.89 and 10.03 seconds after process launch respectively. Other runs saw HTTP timeouts even for the watch page. A prepared switch is not a prediction of first-play latency, Twitch delivery, acoustic latency or OBS capture.

**Pasted watch link** Three successful runs per portable build started with an empty library and a fresh cache. After the first playback the same mix link was added again. Numbers are medians.

| Action | 0.8.8 | 0.8.9 |
| --- | ---: | ---: |
| Initial queue confirmation | 19.00 s | 6.57 s |
| Paste to first playing state | 34.95 s | 8.40 s |
| Repeat queue confirmation | 6.62 s | 0.9 ms |

The new cold starts took 6.89, 8.40 and 10.11 seconds. An earlier 0.8.9 build without the early download had a 9.95 s median. Network variation prevents attributing the difference to that change alone. Two of the older runs had to open the network stream again. A separate 0.8.9 run added the saved library entry in 0.8 ms before playback started. Repeated connection failures in other trials prevented any playback. The successful-run table excludes those timeouts. The dock now reports a timed-out lookup after its 18-second budget without starting another lengthy catalogue lookup.

## An early end or stalled connection interrupted audio

**Symptom** Playback reported an interruption at 67.2 seconds. A temporary outage could also consume an unheard order. A retry timer could delay the next song after a file had finished downloading.

**Cause** A TLS response stopped after 1,130,496 of 2,265,067 promised bytes. The old player drained its buffer and started a new playback session. A clean short response could be mistaken for a full recording.

**Fix** Allow FFmpeg to reconnect at the missing byte of a seekable response. Validate duration and retain fatal diagnostics even after repeated transport warnings. Allow four seconds of buffered PCM without waiting for a full buffer to start. On a stall, use the actual remaining buffer to decide when to open a matching verified copy. Resume at the next complete queued frame with the same gain and output. A late short copy cannot override a confirmed duration. Retain the queue on temporary connection loss. Cancel retry waits on file completion and generation changes. Pause and skip remain available.

**Verification** A loopback server cut a synthetic WebM response in half. The resumed decode matched every sample of the reference. A clean short WAV and a stalled response both finished in one session with zero inserted silent frames. The original clean short response left a 390 ms interval across sessions. A separate test stalls immediately after a 92.88 ms block. Tests also cover a ready file arriving during backoff, three 503 responses before a priority request succeeds, a permanent 403, a long outage and exactly one final redemption decision. In a separate test the final portable build played the full first song from YouTube with one session, 10,336 spectrum frames and no stalled position samples through 175.70 s. Playback advanced automatically to the second song. All five subsequent skip commands reached the expected track with a median of 8.5 ms. All six copies had finished analysis by 15.52 s after launch. No network faults were injected in the live test.

## Six similar bars and a flash after seeking

**Symptom** Dense arrangements looked flat, percussion barely stood out and seeking could lift all six bars at once.

**Cause** The old shoulders followed the middle pair closely. Partial FFT windows and the first samples after a seek could look like simultaneous attacks in every band.

**Fix** Wait for the first complete 2048-frame window. Learn the new spectrum over its first four updates. Give low mids more weight on one shoulder, separate the outer transients, expand small differences and shorten the spring release. Each accent brightens its own bar. The stereo glow remains optional and defaults to off.

**Verification** Replayed the same 1,410 seven-value spectrum frames from a 24-second music excerpt at 17 ms intervals. For frames with a peak above −40 dBFS, the median mean absolute difference between neighboring bars rose from 17.0% to 22.1% of the moving range. Frames with a tallest-to-shortest difference below 25% fell from 14.1% to 7.1%. A 51 ms bass pulse took 51 ms to lose half its excess height, down from 85 ms. Replaying all 10,336 frames of the first song raised median adjacent contrast from 16.4% to 22.3% and reduced nearly flat frames from 11.6% to 5.3%. Live seeks to 63, 118 and 44 seconds in the final build took 36.7 to 38.6 ms to reach the new playing state. Peak bar heights in the first 140 ms were 74%, 77% and 60% respectively. Browser tests covered all themes, the dock, pause, independently disabled lighting and seeking.
