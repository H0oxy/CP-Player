# Playback, Twitch and widget fixes in 0.8.7

## Repeating EventSub errors on channels without points

- **Symptom** A channel without rewards repeatedly saw a 403 toast, eventually every 30 seconds.
- **Cause** The rewards listener retried a permanent channel eligibility failure like a temporary outage. Returning from the listener would also have ended the login.
- **Fix** Recognize HTTP 403 with the specific partner or affiliate requirement. Park that listener until an explicit retry or a new login. Keep token validation, account state and outstanding decisions independent. The dock shows the reason and offers a local test order. The test goes through the normal music filters, queue priority, playback and widget events with the name Тест. It has no Twitch redemption, point refund or reward history entry. An already banned request URL is rejected before contacting the catalogue.
- **Verification** Local Helix responses reproduce the exact 403, verify no retry past the first backoff and no notices, then allow an explicit retry. A different 403 remains an error. Engine tests check a cached test request, blocking, priority, widget attribution and an empty Twitch reply channel. The dock test checks the status and both actions. No real channel was used.

## Silence when selecting the next track

- **Symptom** A skip could show preparation and loading even when prefetch was active.
- **Cause** Resolving a stream, caching its complete file and decoding its first samples are separate steps. A manual selection used to drop the audible playback before the new decoder had audio.
- **Fix** Prime one decoder for the predicted next item. Give local cache completion a 45 ms head start, cut short by an explicit selection. Keep the current output running during preparation. Check the selection ticket, playlist or queue membership, route and current rules before switching. Re-read the queue entry to preserve fulfillment changes. A second skip advances past the pending choice. Pause and seek cancel it.
- **Verification** Run the ignored manual_handoff_latency test with CP_PLAYER_SWITCH_SAMPLES=5. The local server delayed the initial file download by 4 s and playback responses by 220 ms. Windows output was muted. Each row gives the median of five transitions from 0.8.6 to 0.8.7.

| Command and time after first output | Click to first new callback, ms | Last old to first new callback, ms |
| --- | ---: | ---: |
| Next at 480 ms | 259.27 → 4.06 | 259.98 → 9.98 |
| Next at 80 ms | 259.91 → 223.95 | 259.98 → 9.99 |
| Queue selection at 80 ms | 269.98 → 222.92 | 270.00 → 9.91 |
| Playlist selection at 80 ms | 259.99 → 238.18 | 260.03 → 10.01 |

The device normally asks for audio about every 10 ms. Callback spacing includes the previous audio block. It is not a measurement of silence at the speakers. A cold selection can still take time, especially if the current track ends before new samples arrive. Regression tests cover consecutive skips, removal, pause and natural completion during a selection.

## Constant haze around the island

- **Symptom** Rounded ends looked uniformly lit and the cover hardly reacted to the beat.
- **Cause** Brightness tracked sustained loudness and long-lived meter heights. Large blurred gradients stayed near full opacity.
- **Fix** Use short band rises for separate low and high accents, with independent stereo weighting and smooth release. Keep a localized cover light, a darker title background and two moving edge highlights.
- **Verification** In Edge, compare six actual covers, steady levels and transients. Replay a 16-second stereo PCM fixture through the Rust spectrum function at 750-frame intervals. On 758 active frames above −30 dBFS, the tenth and ninetieth percentiles of the halo opacity changed from 0.624 and 0.973 to 0.252 and 0.899. Node tests check stereo balance, position, release and unchanged wave heights.
