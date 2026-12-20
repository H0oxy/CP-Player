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
