# OBS widget playback and request credits in 0.8.1

## Video fell behind the music

**Symptom** Clips started on earlier frames after a seek or pause. A delayed video stayed late even after the connection recovered.

**Cause** Stream copy needs the preceding keyframe to decode the requested frame. The old fragmented MP4 discarded the offset between those frames. The widget rounded the start position to tenths of a second and never corrected subsequent drift.

**Fix** Keep the decoder preroll in a fragmented MP4 with an edit list. Delay the movie header until packet timestamps are available and flush 400 ms fragments. Keep the existing stream copy and Auto read-ahead limit. Start at millisecond precision. On playback and every 250 ms, compare the muted video position with the player's audio clock. Correct the video rate outside a 20 ms dead band and reset it when closing the stream. Audio speed is unchanged.

**Verification** Tested the Windows portable build in muted headless Edge with a local 36 s H.264/AAC stream. All 1,080 frames carried verified frame numbers, with keyframes every four seconds. The table shows median absolute differences between the frame drawn on a canvas and the widget's extrapolated audio clock in manual Clip mode. Each row uses the final 16 of 24 samples taken about 120 ms apart, allowing roughly one second for recovery.

| Action | 0.8.0 | 0.8.1 |
| --- | ---: | ---: |
| Start | 76 ms | 11.5 ms |
| Seek to 14.73 s | 2799.5 ms | 10.5 ms |
| Seek back to 5.45 s | 1504.5 ms | 8.5 ms |
| Resume | 568 ms | 10 ms |
| Hold only the video for another 910 ms, then resume | 1464 ms | 8 ms |

In a separate Auto run, visible clips had medians of 10 to 21 ms per action after the first second. The first frames during expansion could still be up to 123 ms off. These tests do not measure OBS output buffering, the physical sound device or upstream A/V errors. The portable regression test checks the MP4 edit list on a seek. Web tests check rate recovery and reset.

## Rapid changes made bars flicker

**Cause and fix** The short release tuned for isolated hits also applied to sustained rapid changes. Track falling motion in a 45 ms envelope independently for each bar. Decay that history over 300 ms and damp repeated reversals. Keep the initial attack and the silence response.

**Verification** Replayed two recorded spectra at 17 ms intervals. Count a frame if any bar was more than 10% of its range above both neighboring samples 51 ms away, or below both. For frames above −40 dBFS, excluding the first 20 and last three, counts fell from 2,361 to 1,616 out of 9,860 on a full track, and from 392 to 232 out of 1,330 on an excerpt. Median adjacent contrast on the track changed from 22.32% to 21.61%. Tests cover alternating 51 ms pulses, a single kick, cymbals and silence.

## Requester text blended into the island

**Cause and fix** The same cover color tinted both the background and the requester text. A long artist name also pushed the requester out of view. Place two soft gradients at opposite corners. Keep the requester in white on a rounded, tinted background in the expanded island, clip and order notice. Reduce the tint under the name for bright accents and truncate the artist first.

**Verification** Compared three island gradients and three credit styles. Checked short and long names in Edge. Across 16 covers, the minimum white-to-background contrast sampled inside the badge with the glyphs hidden was 6.02 to 1 without added light and 5.68 to 1 with both stereo lights driven to 0.285 opacity. A long order notification measured 6.52 to 1.
