# CP Player local latency measurements

## Concurrent orders in 0.8.3

| Local Windows test | 0.8.2 | 0.8.3 |
| --- | ---: | ---: |
| Second event to card change | 1400 ms | 500 ms |
| Ten events to last card start | 16.25 s | 1.83 s |
| Add one search hit | 1606 ms | 0.89 ms |
| Set playlist position, 500 / 5000 tracks | 0.97 / 2.45 ms | <0.001 ms each |
| Cached priority order to output | 9.95 ms | 6.38 ms |
| New priority WAV to output | 29.28 ms | 30.01 ms |

Edge at 60 Hz with five real covers received synthetic accepted events. The second arrived about 400 ms after the first. Each browser row is one run to the first animation frame with changed text. In a burst, the last card now summarizes eight orders. A cover roll lasts 380 ms and can be disabled. See [order handling](bugs-0.8.3.md).

Other rows use release medians. Five server calls added extensionless loopback WAV URLs with real yt-dlp versus a seeded search cache with known durations. Initial search and playback are excluded. Position updates use nine trials, batching 20,001 iterations for the in-memory path. Disk writes now run separately. Five muted runs of each switch scenario measured the first callback. The median interval across consecutive output callbacks stayed near 10 ms in all seven cases. Sub-period differences can reflect callback phase. Live Twitch, OBS and network sources were outside the comparison.

## Direct audio and repeated requests in 0.8.2

An allowed single-file URL can go straight to FFmpeg even with query parameters. The path selects the demuxer. The decoder and cache use the full URL, while the display title uses the filename. Supported extensions are WAV, MP3, FLAC, OGG, OGA, OPUS, M4A, AIF and AIFF. The decoder must produce audio and report a finite duration without a bitrate estimate. Direct probes disallow redirects and external M4A data references. Orders that need view or like counts still use the catalogue. The same file probe also handles single-track imports, missing playlist durations and replays.

The player remembers the exact YouTube search of an accepted request in memory. Whitespace is normalized and case is preserved. A repeat can use a matching eligible stream up to 30 seconds old or a completed local file with metadata up to five minutes old. The search must still match the route and recording. The player rechecks channel rules for every request. New searches, alternate recordings, platform pages without a usable result and remote playlist listings still need yt-dlp.

The Windows test used the same portable tools beside the two Cargo test binaries. Each version placed five distinct orders for three-second WAV files over loopback HTTP. The file names ended in `.wav?v=1`. Run `engine::tests::latency::order_latency` alone with `CP_PLAYER_ORDER_SAMPLES=5`. Compare `catalogue` in 0.8.1 with `query-file` in 0.8.2. The new `catalogue` case uses an extensionless path. Both outputs were muted and loudness leveling was off.

| Median from receipt in the player | 0.8.1 | 0.8.2 |
| --- | ---: | ---: |
| Accepted and queued | 2463.9 ms | 29.7 ms |
| First observed playback progress | 2499.0 ms | 39.2 ms |

Plain WAV links already used FFmpeg and took about 39 ms to start in both versions. These measurements exclude Twitch delivery, internet access and physical device latency. They do not predict the duration of a new YouTube lookup.

A separate test interrupted a playing playlist with three different `.wav?v=1` orders per build. It used the same portable tools, a muted Windows output, a 16-second stereo backing track and the real widget over SSE in headless Edge at 60 Hz. Browser timestamps were aligned to the player using loopback clock samples before and after the run. The table shows medians from receipt. The sound measurement uses the first output callback that consumed the new track. The visibility measurement uses the computed opacity of the accepted notification on each animation frame.

| Priority order during playlist playback | 0.8.1 | 0.8.2 |
| --- | ---: | ---: |
| Widget receives the accepted title | 1480.8 ms | 29.5 ms |
| First audio callback for the order | 1515.1 ms | 33.6 ms |
| Accepted notification at 90% opacity | 1494.2 ms | 274.6 ms |

The initial receipt notification, transitions and display intervals are unchanged. OBS capture, the physical display and live Twitch traffic were outside this test.

## Widget synchronization in 0.8.1

The player sends the latest stereo spectrum every 17 ms while the OBS widget is active. The fallback poll interval is 33 ms. The two central bars and the lights use 18 ms transitions. The other bars use 40 ms. A fast-falling reference with a 36 ms rise detects attacks spread over several updates. The previous release times and the 2,048-sample analysis window remain unchanged. The audio path has no additional buffering.

The comparison used the default Windows audio device at zero player volume, the production SSE route and a compact widget in headless Edge at 60 Hz with the Currents album cover. Test-only instrumentation logged the source frame number, callback time and CPAL playback offset for each block. The median offset was 33.4 ms. Loopback clock samples aligned the browser and Rust clocks at the start and end. Each animation frame recorded rendered heights and computed light opacity. All times below are relative to the estimated output time of the source sample. Negative values mean an early visual response.

Two runs per version each contained sixteen 85 Hz and sixteen 1 kHz pulses on a continuous two-tone stereo signal at 44.1 kHz. Each pulse raised one component from 448 to 14,336 peak PCM units for 185 ms every 811 ms. Search for the first threshold crossing from 80 ms before to 350 ms after each onset. Medians and nearest-rank p95 values count detected pulses only.

| Threshold | 0.8.0 median | 0.8.1 median | 0.8.0 p95 | 0.8.1 p95 |
| --- | ---: | ---: | ---: | ---: |
| Bass bar at 80% height | 21.8 ms | 15.4 ms | 189.4 ms | 26.8 ms |
| Melody bar at 80% height | 100.5 ms | 7.1 ms | 181.3 ms | 18.7 ms |
| Bass light at 60% opacity | 57.5 ms | 7.9 ms | 78.7 ms | 24.6 ms |
| Melody light at 60% opacity | 108.8 ms | 7.1 ms | 181.3 ms | 18.7 ms |

The old bass bar missed two of 32 crossings. All four signals reached their thresholds on every pulse in 0.8.1. The earliest new crossing was 9.4 ms before the estimated output time. Individual timings depend on sample and display phase.

One run per version continued with the same 16-second synthetic stereo music fixture used in the earlier tests. Select 125 ms grid points with a rise of at least 8 dB between adjacent 20 ms RMS windows and a final level above −42 dBFS. Of 23 candidates, 15 had at least ten percentage points of bass bar and light movement in both versions. Median time to half the local rise fell from 20.0 to 8.4 ms for the bar and 37.5 to 8.4 ms for the light. The slowest bar response in this smaller set increased from 36.8 to 66.4 ms. A local rise spans the minimum from −75 to −10 ms and the maximum from 0 to 125 ms.

This measures a browser frame against the output device clock. It excludes acoustic delay, physical display scanout, a separate virtual cable and any additional buffering or offsets in OBS.

## Playback and first-play loudness in 0.8.0

The player prepares three to five upcoming entries (default five) with at most two background downloads. A priority order promotes matching preparation and suspends unrelated preloads until audio is ready. The current playlist keeps playing during that wait. A loopback test checked the first five entries and excluded the sixth.

These are medians from ten isolated runs per version on the same Windows output with muted local WAV playback and leveling disabled. Action times start at the playback command. Intervals measure successive output callbacks across the transition, including the normal device period of about 10 ms. They do not measure silence or include a Twitch round trip.

| Transition | 0.7.7 | 0.8.0 |
| --- | ---: | ---: |
| New priority order, command to first output | 39.94 ms | 37.79 ms |
| Cached priority order, command to first output | 9.48 ms | 9.97 ms |
| Ready playlist entry, callback interval | 9.99 ms | 10.00 ms |
| Ready queued order, callback interval | 9.99 ms | 10.01 ms |

Ready transitions stayed within the same device period. The small sample does not establish a general speedup for new orders.

With no local copy, two comparable audio streams for the same recording can compete to deliver decoded PCM. The losing decoder stops once the winner is ready. In five loopback FFmpeg runs with an artificial 450 ms delay on the primary WAV and no delay on the alternate, median time to first PCM fell from 482 ms with only the primary to 28 ms with both. This excludes the audio device. Actual availability and delay depend on the catalogue and network.

On a first play without a stored measurement, a K-weighted 400 ms window updates every 100 ms. The gain targets −14 LUFS and limits sample peaks to −1 dBFS. This is a sample guard, with no true-peak guarantee. FFmpeg's EBU R128 meter measured two eight-second versions of a synthetic music mix at −26.2 and −10.2 LUFS before leveling and −14.3 and −14.1 LUFS after it. The difference fell from 16.0 to 0.2 LU. The test uses an in-memory render and independent metering, so it excludes device latency.

## Sustained music accents in 0.7.7

The widget still receives the same five levels. It now uses the contrast between the 500–1800 Hz and 1800–5200 Hz bands to keep a melodic peak in place through small fluctuations. A strong attack overrides this preference. The outer bars decay faster than the center. All time constants use elapsed milliseconds. The bass bar interpolates over 20 ms in CSS and the other five over 80 ms.

The comparison repeated the Gravity experiment below with the same analyzer output, 161 reference frames and two layout scales. The measurements include CSS interpolation in Edge. The excerpt guided the tuning. No song identity, timing data or preset animation is used by the widget.

| Metric on Gravity | Apple demo | 0.7.6 | 0.7.7 |
| --- | ---: | ---: | ---: |
| Leader changes with a 3 percentage point margin | 11 | 23 | 10 |
| Mean absolute change per bar per frame | 1.77% | 2.85% | 1.85% |
| Mean difference between the tallest and shortest bars | 55.2% | 47.2% | 56.0% |
| Fourth bar tallest in frames 71–128 | 58/58 | 21/58 | 53/58 |
| Frames sharing a tallest bar with Apple, including ties | 161/161 | 69/161 | 106/161 |
| Mean absolute difference from Apple across all six heights | — | 14.9 pp | 12.1 pp |
| Either central bar tallest, including ties | 145/161 | 145/161 | 160/161 |

The central bars still lead more often than in the Apple presentation. The visible timer only provides approximate alignment. This short comparison cannot establish the exact response of an iPhone.

On the separate 408-frame synthetic music fixture described below, mean frame-to-frame movement fell from 3.72% to 2.61%. Mean height range narrowed from 51.4% to 48.2%. In a paired test of the 20 bass pulses, all reached 80% height. Median onset to threshold changed from 59.8 to 57.6 ms and p95 from 76.3 to 71.4 ms. Both differences are within one display frame at 60 Hz. This test excludes transport, audio hardware and OBS.

## Music wave in 0.7.6

Apple describes [Now Playing as system UI](https://developer.apple.com/news/?id=qpqf1gru). Its [description of media playback in region 5040c-2](https://patents.google.com/patent/US11842028B2/en) links the wave to current audio output and the colors to album artwork. The documents reviewed do not specify a mapping from frequencies to bars or animation timing. CP Player uses its own mapping from the existing five stereo frequency ranges to six rounded bars. Two adjacent central bars carry bass and midrange accents. Higher frequencies can lift either edge.

The visual reference was the music player showing “Gravity” by Beach Bunny in the [September 2022 Apple event](https://podcasts.apple.com/us/podcast/apple-event-september-2022/id1473854035?i=1000578734358), around 1:12:44–1:12:50. I measured six vertical spans through their centers in 72 compact and 64 expanded frames. Heights were normalized by the tallest observed bar in each shot. The mean difference between the tallest and shortest bar per frame was about 52% and 54% respectively. The music demo is a short design reference. It does not establish how every iOS version responds to a given recording.

Both CP Player versions ran side by side in Edge with the same 30 Hz input from the synthetic music fixture below. The test read the compact bars' rendered heights after CSS interpolation, sampling the animation frame closest to each of 408 timestamps in the two active intervals. Percentages use the 20 px and 32 px full scales of the two widgets. Changes across the break were excluded.

| Metric | 0.7.5 | 0.7.6 |
| --- | ---: | ---: |
| Mean tallest-to-shortest difference per frame | 9.9 px (49.5%) | 16.4 px (51.2%) |
| Mean absolute change per bar per 1/30 s | 7.36% | 3.67% |
| Median time to 80% height on the 20 bass pulses below | 61.5 ms | 59.7 ms |
| 95th percentile on those pulses | 75.9 ms | 75.9 ms |

Both versions used a 33 ms level interval for the pulse test. The small median difference is well within one display frame. The main change is smoother motion with a larger visible height range. No live OBS or device latency was measured.

### Same-song comparison with the Apple demonstration

The [Apple event](https://podcasts.apple.com/us/podcast/apple-event-september-2022/id1473854035?i=1000578734358) shows [Gravity by Beach Bunny](https://beachbunny.bandcamp.com/track/gravity). A separate comparison used 161 consecutive frames at 30000/1001 fps, including the expansion. The first frame showing 1:20 on the player clock was used as the 80 s anchor. The clock advanced to 1:21 exactly 30 frames later. The resulting track positions span approximately 76.13–81.47 s. This aligns the visible counter with the album recording. The presentation may be edited, so this cannot establish the exact audio input to iOS or its latency.

The 0.7.6 stereo analyzer processed the band's stream from the start at 44.1 kHz. Both widget layouts in Edge received five levels 30 times per second. The browser test warmed up the display state through 72 s, then sampled rendered heights on animation frames. Each Apple frame was paired with the closest browser observation by song time. To remove the size change, each series was scaled by its own observed maximum in each layout, blending the two scales over frames 78–87 (zero-based).

| Metric on this excerpt | Apple demo | CP Player 0.7.6 |
| --- | ---: | ---: |
| Frames with a tallest bar in position 3 or 4, including ties | 145/161 | 145/161 |
| Changes in the leading bar with a 3 percentage point margin | 11 | 23 |
| Mean absolute height change per bar per frame | 1.77% | 2.85% |
| Mean difference between the tallest and shortest bars | 55.2% | 47.2% |

The leading bar was retained until another exceeded it by more than three percentage points of normalized height. Across frames 71–128 (roughly 1:18.5 to 1:20.4), the fourth bar was tallest in all 58 Apple frames and 21 CP Player frames. The main difference on this track is how long the peak stays in place. These observations describe one short excerpt.

## Widget bars in 0.7.5

The 0.7.4 and 0.7.5 compact widgets ran side by side in headless Edge on Windows. The source was a 44.1 kHz stereo sine at 85 Hz, stepping from 512 to 16,384 peak PCM units for 185 ms every 811 ms, starting at 1 s. Each version's Rust analyzer processed the preceding 2,048 frames at its nominal update interval (66 or 33 ms). The test replayed these precomputed levels on the source timeline through the respective widget JavaScript and CSS.

On each animation frame (about 60 Hz), the test read the rendered height of the center bar using `getBoundingClientRect()`. All 20 pulses crossed 80% of the 20 px bar area in both builds. The median time from pulse onset to this threshold fell from **128.3 to 59.0 ms**. The 95th percentile fell from **159.0 to 75.4 ms**. These times include sampling cadence and CSS interpolation. They exclude analyzer execution time, actual event transport, device latency and OBS capture.

A separate 16 s synthetic stereo track with drums, bass, keys, volume changes and a break ran through both analyzers and widget scripts at 15 and 30 Hz respectively. The table covers all five JavaScript target heights before CSS interpolation in the intervals [0.2, 6) and [8, 15.8) seconds, omitting the intro, break and final fade.

| Metric | 0.7.4 | 0.7.5 |
| --- | ---: | ---: |
| Median height | 75.3% | 55.0% |
| Mean absolute height difference across adjacent pairs, relative to full scale | 15.8% | 27.5% |
| Share of heights at or above 95% | 37.5% | 0.5% |
| Share of heights at or below 20% | 4.4% | 1.7% |

## Track transitions in 0.7.4

Baseline `a7d8379` (0.7.3) and 0.7.4 ran on the same Windows PC in the Cargo test profile with FFmpeg 9.0.2 on PATH. The test recorded callbacks that consumed actual source frames while both volume sliders were zero. Times are milliseconds, nearest rank, ten repetitions per configuration. With ten samples p95 is the slowest run.

### Single output

| Interval | p50 before → after | p95 before → after |
| --- | ---: | ---: |
| Playlist to next playlist song | 90.10 → 10.01 | 100.11 → 10.04 |
| Order to next order | 90.10 → 10.00 | 90.17 → 10.06 |
| Order to next order with a delayed origin | 340.16 → 10.00 | 360.08 → 10.70 |
| Skip command to playlist audio | 50.78 → 8.51 | 120.06 → 10.04 |
| Skip command to queued order audio | 50.29 → 8.64 | 60.09 → 10.68 |
| Priority request for the prepared next URL to audio | 51.95 → 5.53 | 57.97 → 9.99 |
| Priority request for a new direct WAV to audio | 126.85 → 39.98 | 140.00 → 49.98 |

The first three rows start at the last callback carrying the previous song and end at the first one carrying its successor. At the observed 10 ms device cadence, consecutive blocks can be 10 ms apart even with no empty block between them. The other rows start at command or request submission inside the player. They include validation for priority requests. The playlist can continue during validation. An active viewer order retains its place. These numbers exclude browser clicks, Twitch delivery and downstream audio.

The fixtures used a loopback server and 44.1 kHz stereo WAV. The previous song lasted 600 ms. Skips and priority requests arrived about 160 ms after the first callback. The first two tracks were cached. The cached priority request targeted the very track predicted by the playlist. A different cached song can still need a decoder launch. The delayed case held the cache download for four seconds and delayed the initial playback response by 220 ms. Its signed stream was already resolved. Slower responses can exceed the remaining PCM buffer. A new YouTube search still depends on yt-dlp and the network.

### Two outputs

The second CPAL stream targeted the first enumerated output. Both streams were muted. The table shows the last-to-first callback interval per output at an automatic transition. Separate clocks can land on different sides of a buffer boundary.

| Transition | Primary p50 before → after | Primary p95 before → after | Stream p50 before → after | Stream p95 before → after |
| --- | ---: | ---: | ---: | ---: |
| Playlist | 140.03 → 10.03 | 150.04 → 20.70 | 143.00 → 9.93 | 147.72 → 11.22 |
| Orders | 139.95 → 10.00 | 169.36 → 10.57 | 140.76 → 9.96 | 169.84 → 10.54 |
| Orders with delayed origin | 380.06 → 10.02 | 410.10 → 10.70 | 387.33 → 9.94 | 421.18 → 10.65 |

This table uses the isolated run. In a separate run overlapping a Windows package build the primary playlist median was 19.32 ms. A prepared priority request took up to 219.84 ms to start under load, compared with 10.65 ms in isolation. Its callback interval stayed below 15 ms because the playlist played during preparation. The measurements do not test physical cable disconnection, OBS capture or viewer latency.

### Browser updates and request checks

On a local test server in Edge, the interval from publishing an already playing track to the first animation frame after changing its visible title fell from 319.34 to 5.02 ms in the panel and from 150.05 to 5.37 ms in the widget. Corresponding p95 values were 590.76 → 12.53 and 292.76 → 25.75 ms. Both builds showed 20 of 20 updates at 937 ms spacing. This test used the real HTML and simulated HTTP events. The Rust integration test checks the two event streams separately.

In an optimized isolated comparison of two blacklist checks per request with 100 synthetic wildcard patterns, the median fell from 67.10 to 0.04 ms over 21 repetitions with unchanged rules. Initial compilation still took about 25 ms. These times overlap the request path and must not be added to the playback measurements.

### Repeating the switch test

Run in isolation with a Windows audio device and FFmpeg on PATH. For the baseline, copy the same switch fixture into a separate 0.7.3 tree. Expose the test helpers `latency::report` and `regression::local` to the parent module, add the callback timestamps from the new test instrumentation and omit the new `initial` field and the separate shared-probe test.

```powershell
$env:CP_PLAYER_SWITCH_SAMPLES = '10'
cargo test --locked --bin cp-player switch_latency -- --ignored --nocapture --test-threads=1
$env:CP_PLAYER_SWITCH_DUAL = '1'
cargo test --locked --bin cp-player switch_latency -- --ignored --nocapture --test-threads=1
```

## Request latency in 0.7.3

The baseline is `6675d74` (0.7.2). Timings are in milliseconds on the same Windows PC. Each row has its own start and end point. Several rows overlap, so adding them would double-count time.

### From request receipt in the player to playback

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

### Notifications and audio components

| Independent interval | Samples per build | p50 before → after | p95 before → after |
| --- | ---: | ---: | ---: |
| HTTP event delivery, 300 ms polling vs SSE | 20 | 154.74 → 0.27 | 263.43 → 0.38 |
| Accepted event published to start of the card animation in Edge | 20 | 357.94 → 10.44 | 493.15 → 13.73 |
| Paced WAV HTTP request to first PCM | 20 | 1734.35 → 332.02 | 1743.42 → 339.13 |
| Paced MP3 HTTP request to first PCM | 20 | 851.47 → 133.46 | 858.42 → 138.68 |
| Last primary callback carrying audio to output finish, primary only | 20 | 261.28 → 40.02 | 265.94 → 40.10 |
| Same interval with a second output | 20 | 260.22 → 72.18 | 263.68 → 79.41 |

The HTTP fixture publishes at varied offsets within each polling interval. The browser comparison used the two real widget HTML files in isolated headless Edge profiles at 500 × 170 with a local test server. Twenty accepted events were spaced 3137 ms apart with an otherwise idle widget. The timer ended on receipt of a callback from the opacity transition start of the notice layer. Both widgets displayed all 20 cards. Those builds held each card for 1.8 seconds. A status update for the same order replaces its current card.

The audio fixture used a two-second 440 Hz stereo sine at 44.1 kHz. Every 20 ms the HTTP server released 4096 bytes of WAV or 512 bytes of 128 kb/s MP3. Faster probing preserved the entire PCM output byte for byte. Device tests used 200 ms of silence, one warm-up and 20 repetitions per output configuration. Both clocks delivered 8820 source frames. Finish time measures the drain after the primary callback. It excludes opening a new device and is not a measurement of silence between songs.

Local MKA decoding itself remained around 31 ms. With the new bounded streaming cache, seeking to 150 s in a 180 s fixture took 30.52 → 34.22 ms for WAV and 31.03 → 32.54 ms for MP3. This small regression is separate from the repeated-order gain, which comes from avoiding extraction.

### Simulated catalogue checks

In separate temporary builds the extractor returned synthetic catalogue records after a requested 50 ms delay per lookup, after acquiring the real process permits. No YouTube or SoundCloud network calls were made. The fallback simulated a rights denial, a candidate search and selection of the matching recording. FFmpeg, loopback WAV and muted CPAL playback were real. The loaded cases again held three background tasks for 1600 ms. Each case used ten different titles. These checks isolate scheduling effects.

| Simulated case | Output p50 before → after | Output p95 before → after |
| --- | ---: | ---: |
| Title search | 151.94 → 122.83 | 164.89 → 155.42 |
| Title search under load | 1743.95 → 130.36 | 1766.87 → 148.03 |
| Alternate recording | 258.91 → 248.92 | 288.24 → 268.88 |
| Alternate recording under load | 1863.93 → 268.07 | 1886.43 → 288.11 |

A separate simulated timeout during SoundCloud prefetch followed by a successful second response left the baseline unable to retry. The new player resolved the recording at playback.

### Repeating the local tests

Run the following PowerShell commands in the Rust checkout with a Windows audio device and the development tools on PATH. The default ignored tests run one short pass unless the sample variables are set.

```powershell
$env:CP_PLAYER_ORDER_SAMPLES = '10'
$env:CP_PLAYER_AUDIO_SAMPLES = '20'
cargo test --locked --bin cp-player latency -- --ignored --nocapture --test-threads=1
```

The current tests report the current player, plus both FFmpeg probing modes. To reproduce the engine baseline, use an isolated copy of the old source, include the same `src/engine/latency.rs` from its engine tests and omit the two lines cloning and publishing the SSE event, since the old engine has only `added`. The Edge and simulated catalogue comparisons used separate temporary fixtures.

In a running build, correlate the local numeric order ID in `player.log` across receipt, validation, extraction or probing, queue insertion, first PCM, first output and widget callbacks. Stage timing records carry elapsed milliseconds without viewer text, redemption IDs or media URLs. The production widget acknowledges after two animation frames, including a local HTTP round trip. Live Twitch delivery, downstream OBS capture, physical cable disconnection and viewer playback latency were outside these tests.
