# Luma Bridge

## Setup and compatibility

Use the Connect action under OBS Widget in the player settings, or open
Liquid Glass or automatic audio setup. Confirm installation, finish any broadcast,
exit OBS completely and reopen it. The player never restarts OBS. The
automatic installer targets a registered OBS Studio 33 Windows x64 install
with the bundled obs-websocket module. It stages the embedded DLL under
the [OBS plugin directory](https://obsproject.com/kb/legacy-plugin-developer-info)
and verifies the installed bytes. New installations use the `luma-bridge` directory.
Older installations keep their existing DLL path to avoid registering a second
copy of the same OBS sources. Portable OBS with a portable marker in
the registered folder uses its local plugins directory.

Bridge calls GetVideoSettings through the in-process obs-websocket API.
It leaves the network server, port, authentication and credentials alone.
[Manual canvas tracking](bugs-obs-canvas.md) is available without Bridge.
The two processes must share the same Windows session. Run one OBS instance
and one player with Bridge enabled.

## Old product name in the plug-in manager and source list

Updating the player left the previously installed DLL and existing scene
labels unchanged. With Bridge enabled, Luma checks the installed DLL once
the connection is offline. It upgrades a recognized pre-migration build or
the previous Luma build without [stream status](airtime.md) in place.
A missing file, unrelated DLL or newer build stays untouched.

On the OBS UI thread the plug-in waits until streaming and recording are
inactive. It renames only the old default music source with the cable ID
and the old default browser source with the exact local widget URL.
Either localized Luma name already in use prevents a rename. Source UUIDs,
transforms, settings and the saved audio device ID remain unchanged.

Temporary-directory tests cover missing and unrelated files, an older DLL,
repeat upgrades and a different build with the current API. A separate
fixture exercised the rename routine with simulated OBS calls. It checked
live outputs, conflicting names, a different port, other source types,
both default labels, repeated synchronization and reference release.

## Plugin appears offline when the player starts first

A test with a helper process holding the shared mapping open worked, but
two standalone processes could lose the mapping name. Each peer now holds
its own Windows mapping handle for its lifetime. Heartbeats expire and
the player rechecks the active scene after a restart. A second player
with another port reports a busy connection.

Verified with a separate OBS 33.0.3 portable profile, a temporary player
and a local track. Starting OBS after playback began and restarting it
during the same track restored both audio and the filter.

## Glass looks opaque or the source is missing

The browser cannot sample the scene behind it. The native filter copies
the source region from the current GPU render target and bends that image
along the animated alpha contour. Both the gallery and settings require
a connected plugin, a working effect and an eligible source. The browser
keeps the normal island until a frame has rendered.

Use one visible browser source per density directly in the program scene.
Keep it entirely inside the canvas without rotation, mirroring or cropping.
If missing, the dock offers to create a 500 by 440 browser source. A hidden
source must be made visible in OBS. Source creation requires confirmation
and is blocked during recording and streaming.

Verified the installation prompt in a narrow dock, rejection before setup,
repeated setup, automatic source creation, refraction over a striped
background, a test order and switching back to the standard island.

## Existing scaled source prompted for another copy in 0.8.4

- **Symptom** The dock offered to add the visible widget. Confirming then
  produced an error reporting an existing source.
- **Cause** OBS 33.0.3 returned a normalized width of 1.000000119 for a
  500 by 440 source at (40, 70) with scale 0.956. The player rejected
  the entire rectangle while the plugin correctly refused a second copy.
- **Fix in 0.8.5** Clamp tiny floating-point overshoots at the far edge.
  Classify invalid transforms separately from missing sources. Dismiss
  stale add prompts and treat an existing source as an idempotent result.
  The original Bridge DLL is compatible.
- **Verification** Reproduced the contradictory messages in a separate
  portable OBS using the same transform. With the fix the identical
  rectangle enabled glass, a second setup request reported the existing
  widget and the scene still contained one browser source for the player.
  Rust tests cover both densities and invalid inputs. Dock tests cover
  source detection during and after confirmation.

## Glass inherited too much album color in 0.8.4

- **Cause** The state-specific island gradient overrode the transparent
  style. The blurred cover and stereo lights also tinted the center.
- **Fix in 0.8.5** Use a maximum artwork opacity of 0.05, lower the
  accent gradient and draw the stereo halo outside the glass outline.
  Use subtle shadows for the bars and small text on bright backgrounds.
  The thumbnail, meter motion and ordinary island are unchanged.
- **Adjustment in 0.8.6** At 5% the album tint was barely visible. Raise
  the artwork opacity cap to 9% while retaining brightness compensation.
  Increase the accent gradient and preview tint without changing the glass
  base, refraction or stereo lighting.
- **Verification** Compared compact and expanded captures in OBS with
  the same cover, music and striped backdrop. Checked a split black and
  white background for title and artist legibility.

## Music is missing or appears twice

The optional Bridge output adds a stereo source to the current program scene.
Repeat the action in other scenes to reuse it. The player changes outputs
at the next track and sends the stream mix independently of headphone
volume. Existing desktop capture can also include the headphone mix.
Check for duplication before broadcasting. Bridge leaves other sources
and track assignments untouched. No system audio driver is installed.

A 44.1 kHz stereo ring separates the audio callback from OBS. Playlist
playback rejoins the current block when OBS returns. Requests use the
stream failure path if the output is unavailable. Tests check channel
packing, cursor wrap and mixer acknowledgements. A local recording with
monitor volume at zero contained stereo music at the OBS project rate
of 48 kHz through a transition from a playlist to a test request.

## Removing Bridge from the dock

An installed Bridge previously had no removal action. OBS can keep the DLL
loaded while its dock is open. The player now waits for the plug-in heartbeat
to stop and retries brief file locks. Cancelling or exiting the player before
OBS closes discards the pending request.

The player only removes a recognized Bridge DLL at the installation path.
It checks the file again after waiting and leaves other files, scenes,
sources and WebSocket preferences intact. Glass falls back to Island and
the Bridge stream output falls back to a single output. Tests use isolated
plug-in directories to check cancellation, earlier builds, replacement
files and restoring the DLL after a settings write failure.
