# OBS canvas placement in 0.8.3

## Problem

The browser source knows its own dimensions but does not know the scene
transform. All layouts used to grow from the top center, so a bottom-aligned
source could expand off screen.

## Setup

In the dock, open the OBS widget settings and enable canvas positioning.
Enable the built-in WebSocket server in OBS 28 or newer, keep authentication
enabled and use Show Connect Info to copy the server password. If necessary,
change the port from 4455 before pasting. No extra plug-in is required.

Place a single visible browser source for each density directly in the program
scene. Use the existing widget URL, optionally with `?scale=2`. Keep the full
500 by 440 source (1000 by 880 at 2x) within the canvas for best results.
Position the source rectangle at the desired edge, including its transparent
area. A browser cannot draw outside its own rectangle.

## Behavior

- Disabled by default. The player connects only to loopback. OBS passwords
  are stored in Windows Credential Manager per installation and port. Use the
  forget action for the corresponding port to remove an entry. The Twitch
  credential names remain unchanged.
- The player uses read-only requests from the [OBS WebSocket v5 protocol](https://github.com/obsproject/obs-websocket/blob/master/docs/generated/protocol.md).
  It checks browser URLs in the active program scene, monitors transforms,
  refreshes on scene changes and periodically reconciles state. Invalid
  passwords require user input before retrying.
- The viewer receives normalized visible bounds and anchor fractions for
  each density. Positive scales, crops, source alignment and the visible
  intersection with the canvas are applied before selecting an anchor.
  Each axis uses its center band from 35% through 65% of the canvas.
- A disconnected server, duplicate visible sources at the same density,
  groups, nested scenes, rotation, mirroring or bounding boxes cannot be
  resolved by this version. The affected layout uses the original top center
  position. The player never moves a scene item.

## Verification

Rust tests cover nine positions, clipping, duplicate sources, separate
densities, persistence, authentication and live scene item updates. Node
tests cover the toggle, port, password handling and fallback. Edge checks
use a 500 by 440 viewport for six themes in three layouts, a cropped viewport,
a request, a 1000 by 880 source and a narrow dock. The protocol fixture runs
on loopback and does not change the user's OBS configuration.
