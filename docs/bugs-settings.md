# Dock settings and music providers

## Navigation in a narrow OBS dock

The dock omitted the sidebar for the stop list and Twitch. Leaving settings
for either page lost the scroll position. Both entry points now open the same
native dialog as the desktop shortcuts. Its header stays outside the scroller.
Back, Escape and the backdrop return to the original view. The Twitch client
ID lives only in the account disclosure. Test changes with the player active
so the fixed transport controls are also visible.

## OBS routing

Bridge sends a separate stream mix to an OBS source. The old UI described
a separate driver and a second capture path, which could duplicate music.
The two output selectors still list Windows devices. Only the stream selector
offers Bridge. Selecting it asks for confirmation before modifying the scene.
The original OBS source ID remains stable for existing scenes.

## Music sources

The old site list only gated viewer requests. The two switches now control
new manual imports and searches too. Loading and saving settings normalizes
the previous domains, keeps both YouTube aliases together and preserves an
explicit opt-out. A saved playlist remains intact. The portable smoke test
loads its offline recording as a saved playlist and checks that adding the
same loopback URL as a new import fails.

## Verification

Rust tests cover legacy settings, disabled search and rejected links before
network I/O. Node tests cover the two output selectors, confirmation, source
edits, dialog navigation and scroll retention. An isolated Edge run checked
the dock at widths from 300 to 1300 pixels with simulated OBS and Twitch data.
