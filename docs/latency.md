# CP Player 0.7.3 local latency measurements

The baseline is `6675d74` (0.7.2). Timings are in milliseconds on the same Windows PC. Each row has its own start and end point. Several rows overlap, so adding them would double-count time.

## From request receipt in the player to playback

Each case used 10 orders per build and a local HTTP server serving a three-second stereo WAV. The order timer started before entering the engine. Acceptance ended at insertion into the queue. Output ended at the first observation of a positive rendered frame count on the muted primary CPAL output. The test polled that counter with a 1 ms requested sleep. Windows scheduling adds some measurement overhead. Playback started from idle with no other song ahead of the order.

| Case | Acceptance p50 before → after | Acceptance p95 before → after | Output p50 before → after | Output p95 before → after |
| --- | ---: | ---: | ---: | ---: |
| New direct WAV on an allowed host | 978.72 → 57.99 | 1099.83 → 80.13 | 1039.02 → 128.92 | 1202.67 → 152.28 |
| Repeat of that URL with a verified copy | 1069.15 → 0.28 | 1162.29 → 0.32 | 1118.85 → 48.92 | 1208.70 → 59.02 |
| Generic yt-dlp extraction, idle | 1083.65 → 925.79 | 1240.58 → 1108.70 | 1158.65 → 988.99 | 1318.48 → 1183.34 |
| Generic yt-dlp extraction, three background jobs | 2799.57 → 931.63 | 3010.77 → 946.51 | 2881.84 → 1000.74 | 3091.96 → 1026.46 |

These are nearest-rank percentiles. With ten observations p95 is the slowest sample. The idle yt-dlp difference varies with process startup and machine load. In an earlier ten-run pass the new idle and loaded p50 values were 1087.85 and 1192.79 ms respectively.

- Both builds used real yt-dlp 2026.10.26 and FFmpeg 9.0.2 full from PATH. The packaged FFmpeg is the pinned 9.0.2 essentials build. The portable smoke test exercises the bundled tools separately.
- The generic cases used a query parameter to keep extraction on yt-dlp. Three metadata jobs were submitted and the server withheld their responses for 1600 ms after order submission. The old build had three active background HTTP requests. The new build had two and could start the urgent lookup immediately.
- The duration limit and normalization were off for these samples. Direct probing requires a known audio extension on an allowed host, no query, fragment or credentials, no platform-specific page handling, and no required view or like count. FFmpeg must decode audio and report a finite duration without a bitrate estimate. Ambiguous inputs use the normal catalogue path. The direct WAV timing does not predict startup on YouTube.
- A repeat needs a matching URL key, a verified local copy and eligible metadata checked in the last five minutes. It must still pass the current restrictions. Missing evidence sends the request through regular validation.
- The 25-second active validation timeout covers retry and fallback work. It excludes waiting for a validation slot, earlier FIFO results, pause and earlier songs. The audit's 58-second figure was an estimate of stacked timeouts.

## Notifications and audio components

| Independent interval | Samples per build | p50 before → after | p95 before → after |
| --- | ---: | ---: | ---: |
| HTTP event delivery, 300 ms polling vs SSE | 20 | 154.74 → 0.27 | 263.43 → 0.38 |
| Accepted event published to start of the card animation in Edge | 20 | 357.94 → 10.44 | 493.15 → 13.73 |
| Paced WAV HTTP request to first PCM | 20 | 1734.35 → 332.02 | 1743.42 → 339.13 |
| Paced MP3 HTTP request to first PCM | 20 | 851.47 → 133.46 | 858.42 → 138.68 |
| Last primary callback carrying audio to output finish, primary only | 20 | 261.28 → 40.02 | 265.94 → 40.10 |
| Same interval with a second output | 20 | 260.22 → 72.18 | 263.68 → 79.41 |

The HTTP fixture publishes at varied offsets within each polling interval. The browser comparison used the two real widget HTML files in isolated headless Edge profiles at 500 × 170 with a local test server. Twenty accepted events were spaced 3137 ms apart with an otherwise idle widget. The timer ended on receipt of a callback from the opacity transition start of the notice layer. Both widgets displayed all 20 cards. During bursts different cards share the same display area for 1.8 seconds per card. A status update for the same order replaces its current card.

The audio fixture used a two-second 440 Hz stereo sine at 44.1 kHz. Every 20 ms the HTTP server released 4096 bytes of WAV or 512 bytes of 128 kb/s MP3. Faster probing preserved the entire PCM output byte for byte. Device tests used 200 ms of silence, one warm-up and 20 repetitions per output configuration. Both clocks delivered 8820 source frames. Finish time measures the drain after the primary callback. It excludes opening a new device and is not a measurement of silence between songs.

Local MKA decoding itself remained around 31 ms. With the new bounded streaming cache, seeking to 150 s in a 180 s fixture took 30.52 → 34.22 ms for WAV and 31.03 → 32.54 ms for MP3. This small regression is separate from the repeated-order gain, which comes from avoiding extraction.

## Simulated catalogue checks

In separate temporary builds the extractor returned synthetic catalogue records after a requested 50 ms delay per lookup, after acquiring the real process permits. No YouTube or SoundCloud network calls were made. The fallback simulated a rights denial, a candidate search and selection of the matching recording. FFmpeg, loopback WAV and muted CPAL playback were real. The loaded cases again held three background tasks for 1600 ms. Each case used ten different titles. These checks isolate scheduling effects.

| Simulated case | Output p50 before → after | Output p95 before → after |
| --- | ---: | ---: |
| Title search | 151.94 → 122.83 | 164.89 → 155.42 |
| Title search under load | 1743.95 → 130.36 | 1766.87 → 148.03 |
| Alternate recording | 258.91 → 248.92 | 288.24 → 268.88 |
| Alternate recording under load | 1863.93 → 268.07 | 1886.43 → 288.11 |

A separate simulated timeout during SoundCloud prefetch followed by a successful second response left the baseline unable to retry. The new player resolved the recording at playback.

## Repeating the local tests

Run the following PowerShell commands in the Rust checkout with a Windows audio device and the development tools on PATH. The default ignored tests run one short pass unless the sample variables are set.

```powershell
$env:CP_PLAYER_ORDER_SAMPLES = '10'
$env:CP_PLAYER_AUDIO_SAMPLES = '20'
cargo test --locked --bin cp-player latency -- --ignored --nocapture --test-threads=1
```

The current tests report the current player, plus both FFmpeg probing modes. To reproduce the engine baseline, use an isolated copy of the old source, include the same `src/engine/latency.rs` from its engine tests and omit the two lines cloning and publishing the SSE event, since the old engine has only `added`. The Edge and simulated catalogue comparisons used separate temporary fixtures.

In a running build, correlate the local numeric order ID in `player.log` across receipt, validation, extraction or probing, queue insertion, first PCM, first output and widget callbacks. Stage timing records carry elapsed milliseconds without viewer text, redemption IDs or media URLs. The production widget acknowledges after two animation frames, including a local HTTP round trip. Live Twitch delivery, downstream OBS capture, physical cable disconnection and viewer playback latency were outside these tests.
