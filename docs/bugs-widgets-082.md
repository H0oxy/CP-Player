# Widget transitions and seeking in 0.8.2

## Auto briefly folded the clip on seek

Seeking replaces the video stream and can briefly mark playback inactive. The
motion probe used to forget a positive result during that handoff. Keep the
decision for the current queue entry, pause the outgoing video and use its last
available frame while replacing the stream. Clear the decision on a different
entry, a mode change, playback ending or clip failure. The stillness timeout
remains active after the seek.

Verified in Edge against an isolated Portable build with a moving local video.
Four individual seeks and four rapid seeks kept the clip layout. A DOM observer
checked for intermediate layout changes as well as the final state.

## Poster showed unrelated or missing art

A list of preloaded URLs has no empty slots and does not guarantee queue order.
Send the next two positions separately, including empty thumbnails and a request
flag. Only the dock and the Poster viewer need that list. Discard stale image
loads when the queue changes. A validated request with missing artwork may
reuse an HTTP(S) thumbnail for the identical playback URL before announcement.

Use a separate full card for each notification. Keep the playing media mounted
behind it and remove outgoing clones after the turn. When a decoded request
takes priority, the front and back cards trade places.

Verified queue order, empty positions, thumbnail reuse and viewer data in Rust.
Exercised requests, consecutive skips, reduced motion and transitions during a
notice in the browser across six themes and three visible layouts.

## Retired theme in saved settings

A saved Spectrum selection would otherwise fail validation and revert to the
default theme. Migrate it to Ticket when loading settings. The settings test
also checks that new writes cannot select the retired theme.

## Compact title alignment and dock preview

The title used to grow to fill the gap between artwork and bars, so even a
short title started at the left. Auto inline margins now split the free space.
When a title overflows, those margins collapse and the existing viewer marquee
and dock ellipsis keep their original starting point.

The dock preview shared its click handler with the settings button. It now
opens the same gallery as the grid button. Move focus to that button before
the preview becomes inert so the close control remains keyboard accessible.

Edge checks covered short and overflowing titles, a track change during a
scroll, expansion and collapse, and dock widths of 340, 392 and 540 px.
Clicking the Island and Poster previews kept the current tab and mode.
Escape closed the gallery and the sliders still opened widget settings.

## Poster sharpness and new styles

The front cover was scaled by 1.02 and the compact face stretched a square
into 58 by 59 pixels. The print now uses its native layout dimensions with
shadows on the cards instead of a filter over the entire stack. Check both
232 and 58 pixel covers at source densities 1 and 2. YouTube SD is tried
before HQ if maxres is absent. SoundCloud can supply a 1080 pixel image.
All upgrades share a 1600 ms deadline.

Saved Vinyl preferences migrate to Panorama without changing the display
mode. The waveform uses the same six smoothed values as the island. Mist
uses browser transparency only. It never requests the Bridge filter.
Panorama and Windows XP keep the clip visible during an order by replacing
the information strip. Check quick skips, pending and accepted orders,
pause and reduced motion in the viewer as well as in the dock gallery.
