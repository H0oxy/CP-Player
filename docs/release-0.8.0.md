# CP Player 0.8.0 release measurements

The public release after **v0.7.2** is **v0.8.0**. Intermediate local builds from 0.7.3 through 0.8.12 were combined into this release. The version numbers in the earlier [latency report](latency.md) and [bug notes](bugs.md) identify those development builds. In particular, the 0.8.0 checkpoint in the old latency report predates the public v0.8.0 tag.

## Repeated Next commands

Median milliseconds from sending a local Skip command to the first observed playing state for the expected next URL. Each column covers five groups of three commands. The last row shows the effect of reaching a track outside the previous one- or two-track lookahead.

| Position in a burst | v0.7.1 | v0.7.2 | v0.8.0 |
| --- | ---: | ---: | ---: |
| First | 39.92 | 39.48 | 9.69 |
| Second | 698.42 | 39.68 | 10.05 |
| Third | 672.28 | 609.32 | 10.03 |

The improvement moved from the second skip in v0.7.2 to all three skips in v0.8.0. Differences of a few milliseconds can reflect polling or the output callback phase. Real networks, cold YouTube lookups, Twitch delivery, OBS rendering and acoustic latency are outside this test.

## Method

1. Build the two old tags in release mode with their locked dependencies. Use the packaged v0.8.0 program for the last column. Run each in a fresh temporary directory on the same Windows PC with the same FFmpeg 9.0.2, yt-dlp 2026.12.12 and Deno 2.9.8. Mute both volumes, turn off the widget and normalization, and leave the v0.8.0 lookahead at five.
2. Serve 20 distinct URLs ending in `.wav` on a loopback HTTP server with byte ranges. Each returns the same 22-second, 44.1 kHz mono PCM tone. Use one ordered playlist and wait for the first track to start.
3. Before each group wait 2.5 seconds. Send `skip` to `/api/cmd`, poll `/api/state` with a 2 ms sleep between requests, check the new entry ID, expected URL and playing flag. Wait 80 ms after each confirmed switch before sending the next command in the group. Record the three elapsed times separately.
4. Use the final complete run below. A previous run overlapped other build work and an interrupted repeat produced no complete comparison. The first complete run also showed the same effect on the second and third switches.

<details>
<summary>All individual samples in milliseconds, in playback order</summary>

| Group | v0.7.1 | v0.7.2 | v0.8.0 |
| --- | --- | --- | --- |
| 1 | 39.92 / 779.60 / 672.28 | 38.25 / 39.77 / 668.33 | 7.46 / 10.05 / 10.23 |
| 2 | 47.56 / 631.59 / 669.74 | 41.40 / 39.20 / 580.80 | 9.72 / 9.53 / 10.04 |
| 3 | 38.65 / 531.13 / 519.08 | 39.05 / 39.68 / 600.20 | 9.69 / 9.53 / 10.03 |
| 4 | 40.29 / 698.42 / 681.12 | 39.61 / 38.59 / 609.32 | 9.50 / 11.33 / 7.36 |
| 5 | 39.44 / 710.17 / 679.54 | 39.48 / 39.89 / 641.39 | 10.34 / 10.13 / 9.65 |

</details>
