# Track changes and visualizer in 0.8.8

## Repeated Next lost an unheard request

**Symptom** The dock removed songs while the previous song was still audible. Repeated clicks could refund a pending request and advance the playlist before any new audio reached the output.

**Cause** Next discarded the last manual choice. The player kept the background sound alive during a slow open, but the dock had no information about that choice.

**Fix** Browse with a separate cursor. Keep queue ownership, playlist position and the history decision until the selected stream can start or the current song ends. An explicit removal or a confirmed failure can still reject the request. When priority is enabled, keep priority requests ahead of the playlist. Expose the selection only to the dock. Mark the matching queue entry or playlist URL and show the target title in the main and mini players. The public widget continues to use the playing track.

**Verification** Engine tests cover advancing across the queue into the playlist, cancelling a selection, pausing, a priority request already opening, two rapid clicks and the subsequent return to the playlist. The muted playback test checks the actual URLs and the order and number of Twitch decisions. A simulated reward never sends a network request to Twitch. Web tests check the title and selected row while the earlier track remains visible.

## Later skips still waited for a decoder

**Symptom** After a fast first skip, the remaining tracks could wait for a new connection. An open could also stall after the local file had become available.

**Cause** The player predicted several tracks but prepared audio for only one. Selecting an automatic request or reaching the end of the current track could restart an in-flight connection.

**Fix** Keep a matching start per distinct recording in the configured three-to-five-track window. Limit speculative remote opens to two in flight and let a click promote its own start. Keep a decoder across reordering when the source, seek and gain still match. Start the lookahead during cold playback startup. Race remote preparation against completion of the verified local copy. Carry a pending open across natural completion only for the matching selection, playback generation, route and entry. Recheck playback policy before output. For remote starts older than three seconds, allow up to 20 ms to confirm that the parked decoder can still supply PCM. Preserve those frames. A failed or unresponsive decoder falls back to a fresh open.

**Verification** Run the ignored switching tests with CP_PLAYER_SWITCH_SAMPLES=5 in isolation. The tests use real FFmpeg, loopback WAV files and muted Windows audio. Times below measure the command to the first callback containing new source frames. The output normally requests a block about every 10 ms. Callback spacing includes the previous audio block and cannot measure acoustic latency.

| Scenario | Median in 0.8.7, ms | Median in 0.8.8, ms |
| --- | ---: | ---: |
| Five consecutive Next commands, streaming | 239.92 | 9.94 |
| Five consecutive Next commands, cached | 9.96 | 9.93 |
| Next at 80 ms after playback starts | 223.95 | 157.01 |
| Select queued song at 80 ms | 222.92 | 140.68 |
| Select playlist song at 80 ms | 238.18 | 152.94 |

The burst test used five runs of five commands with resolved URLs, 700 ms of initial warm-up and 65 ms between first output and the next command. The slow server delayed complete file transfers by 4 s and streaming responses by 220 ms. The streaming 95th percentile dropped from 259.99 to 10.57 ms. The early-click rows use five runs each. A separate repeat with distinct tones in the left channel checked the decoded frequency band and silent right channel on all 50 transitions. A test with the HTTP listener closed after preparation verified that a six-second-old start still yielded every frame of a two-second recording. See the [earlier measurements](bugs-0.8.7.md) for the original single-click results.

The delayed EOF test started an 800 ms request with about 600 ms of playback left. Two opens became one. The interval from the final old callback to the first new callback fell from 850 ms to 270–290 ms. A second case cancels an indefinitely stalled order after EOF and starts the next song. The separate late-download test timed out after 2 s before the fix and reached a callback about 90 ms after releasing the copy. Network latency, catalogue lookup and the output device can still delay a cold track.

As an additional check, both Windows ZIPs played a six-track loop with normalization enabled. Each track started with a distinct tone and channel combination. After warm-up, all 30 changes in each build matched the requested audio with no additional HTTP requests to the source. Median command-to-dock playing events were 6.09 ms in 0.8.7 and 5.90 ms in 0.8.8. These are separate runs with a different measurement endpoint from the callback test above.

The packaged app also ran a five-skip test 3.55 s after initial playback. The loopback server delayed sequential streams by 220 ms and file transfers by 5.5 s. With age-only invalidation, the first switch took 274.68 ms. Checking decoder output instead brought it to 7.24 ms, with 3.21–10.40 ms across all five. The measurements describe one controlled run on each build. Real network response times vary.

## Abrupt light changes and synthetic dock motion

**Symptom** Small attacks made the whole outline flash. The dock looped an unrelated animation at constant volume.

**Cause** Fast attack values drove both the wave and the halo. A nonlinear opacity curve exaggerated peaks. The dock did not subscribe to the meter.

**Fix** A single time-based model now serves the dock, preview and viewer. Six damped bars retain velocity across samples. The outside bars pick up snare and cymbal transients while the adjacent bars follow slightly later. The glow follows slower stereo envelopes with a maximum opacity of 0.23. It defaults to off and respects existing saved preferences. The dock requests the seven-value stereo meter over its existing state stream.

**Verification** Tests exercise unequal frame intervals, silence, session changes, pause, independent channels and identical dock and viewer values. A 16 s music trace with 939 consecutive FFT windows at approximately 17 ms intervals reduced the largest single-step change in halo opacity from 46.3 to 0.9 percentage points. The 95th percentile fell from 24.4 to 0.3 points. These are opacity values before browser compositing. Headless Edge checked two dock widths and all five alternative designs in compact, cover and clip modes.
