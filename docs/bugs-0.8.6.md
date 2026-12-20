# Dock, playback and viewer fixes in 0.8.6

## Manual saves hid the action and could overwrite other edits

- **Symptom** A success toast covered the save button. The settings form resent unrelated fields. The Twitch Client ID was visible in two places.
- **Cause** The dock waited for a form-wide submission, including data loaded before edits in another window.
- **Fix** Send only changed fields. Serialize writes, combine pending edits to a field, debounce text for 500 ms and existing reward edits for 700 ms. Flush on navigation. Commit masked client IDs on change, since replacing a client ends its session. Keep reward creation explicit. Preserve errors in place with a retry after a failed write.
- **Verification** Node fixtures cover concurrent edits, late replies, restart, failed writes, masked IDs and reward updates. Edge exercises settings in a 390 px dock with local responses.

## Unnecessary transport menu and missing back button

- **Symptom** The main overflow sheet offered only one action. The mini player lacked the back control.
- **Cause** The transport used the same menu pattern as multi-action queue rows and omitted one action from the mini player.
- **Fix** Confirm the direct block action within three seconds against the same entry and player instance. Use the existing back command in both layouts.
- **Verification** Switch tracks during confirmation, then confirm twice on the new track. Check the command identity and the mini player layout.

## Startup looked like a new download

- **Symptom** The dock showed a loading label even before the first output callback for a ready file. A late queue item could occupy a slot needed by the next song.
- **Cause** The UI treated any pending output as network traffic. Gain analysis held a download slot and disk writes held the cache lock.
- **Fix** Wait 180 ms before displaying a load indicator and distinguish local startup. Allow the queue head to take one reserved slot when both regular downloads are busy. Promote an existing waiter on reorder. Serialize loudness analysis separately and write its snapshots outside the cache lock.
- **Verification** Exercise promotion with both regular permits held, offline playback, reordering and late gain analysis. Five muted loopback runs per scenario kept the median interval between adjacent output callbacks near 10 ms. This interval includes the device clock and is not network latency.

## Pixelated or delayed covers and abrupt color changes

- **Symptom** The two OBS browser contexts often loaded a thumbnail only on track change. Large layouts could enlarge a small image. A late cover could rewind the dock clock.
- **Cause** Artwork did not follow audio lookahead, and updating the whole player on image completion reapplied an old elapsed time.
- **Fix** Warm up to five upcoming covers, keep twelve entries per context, try larger YouTube and SoundCloud variants and fall back to the original. Refresh only the artwork. Crossfade the dock background and interpolate the current palette over 780 ms. Use the optional scale=2 widget URL with a 1000 by 880 browser source for larger scenes.
- **Verification** Check fallback, eviction, stale loads, interrupted transitions and the disabled state. Edge reused a real preloaded JPEG without a second HTTP request even with no-store. Check the midpoint between two covers and bounds at both output scales.

## Quiet edge bars and glow over the Orbit rays

- **Symptom** The middle bars dominated the wave, and a single glow followed the entire widget outline.
- **Cause** A fourth power suppressed the outer bands. The meter combined stereo energy without exposing separate channel levels. The shadow included the moving bars.
- **Fix** Detect smaller upper-band transients and shorten their attack. Append left and right RMS only for stereo=true requests. Drive the two background lights independently with a 26 ms attack and 150 ms release. Draw the Orbit rays above the light.
- **Verification** Use left-only, right-only, opposite-phase and mono signals, snare and cymbal transients under louder bass, and a recorded spectrum. Inspect the Orbit cover, mini and clip layouts at peak brightness.
