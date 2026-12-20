# OBS dock checks for 0.8.4

## Dragging across the end of a playlist

Dragging the first track in the upcoming list could leave the old track first.
The full playlist editor keeps the playing or next track as the position anchor.
The dock instead sends the ordered URLs visible at drag start. The engine compares
them with the current four-track window and swaps only those slots, wrapping if
needed. A stale preview fails without changing the playlist. Rust tests move
5 past 1 in the window 5, 6, 1, 2, undo the move and reject stale windows.
The web tests cover the corresponding commands and a restart during a drag.

## An interrupted song lost its position

Moving a different song ahead of an interrupted song discarded the resume
entry when the player took the next track. Playback now consumes the saved
position only on a matching playlist ID and URL. Removing the song or
selecting another playlist invalidates it. Regression tests interrupt at
90 seconds, move another song ahead, check prefetch order and resume at 89
seconds with the existing one-second overlap. A second interruption used to
overwrite the first position. Earlier songs now keep playback coordinates
without retaining decoders. Tests interrupt a second song at 45 seconds,
resume both at 44 and 89 seconds, and verify that explicit playback starts
at zero even when a preloaded entry still has the old position.

## Queue changes while a menu is open

A new arrival replaced the menu's row nodes. Moving a row could then silently
do nothing. Resolve the row and its neighbor by ID at click time. The server
also rejects a missing source instead of confirming a move that did not happen.
A web regression test first reproduced a missing command, then verified the
move after an arrival and the warning after a removal. Engine tests cover
stale play, move and remove commands without sending a second Twitch reply.

## A playlist title is not an identifier

Two playlists can have the same title. Looking up the playing source by name
opened the first match. The panel now receives the source playlist ID and uses
it even when the background selection has since changed. The widget gets no
library IDs. Rust and web tests exercise two playlists with the same name.

## A late import could overwrite a different form

Completing a link import after changing playlists cleared the new field if
it happened to contain the same URL. Update only the original form and show
a separate result notice after navigation. A web test enters the same link
in another playlist before the first import finishes. Opening a playlist at
the current library revision also reuses the loaded tracks without a second
request. The web tests count library reads when switching between two lists.

## Manual tracks and Twitch priority

A manually queued track at the head could prevent a viewer request from
interrupting a background playlist. With immediate requests enabled the player
prepares the first Twitch request and removes that exact entry on failure.
If the background ends before that request is ready, keep the marked request
first. Tests exercise natural completion, skip, failure, pause and priority off.
Manual tracks share playback controls but never consume a redemption slot,
generate a refund or disappear on Twitch logout. Tests cover a rejected
priority request, logout and background → viewer → manual → viewer playback
with a local audio server. A boundary test covers 127, 128 and 129 manual entries.

## Dock layout

Large cover images expanded the sidebar and a dangling CSS declaration broke
the flex layout of the add form. Sidebar art now has a fixed 33 px square and
the input can shrink beside the submit button. Checked in Edge with local
fixtures, including a 320 px dock, 600 px artwork and a 128-entry queue.
