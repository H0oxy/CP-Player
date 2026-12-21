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

Connected sources used to retain large setup cards. A compact status now
sits beside each category heading, with the original detail on hover.
When setup or recovery is needed the corresponding action returns. Edge
checks at widths from 300 to 1300 pixels cover the header and gallery control.

## DonateX sign-in

The previous form only accepted a personal external token. The OAuth setup
now shows the exact redirect URI, uses a public client with PKCE and keeps
the token option available. A late refresh failure could also show a login
prompt after disconnect. With no saved credential, only a vault failure
overrides the disconnected status. Local callback and browser tests cover
both login methods, refresh, disconnect, and recovery after restart.

A browser error before consent can indicate a missing subscription permission
(ID2051) or an invalid Client ID (ID2052). The panel now explains both while
sign-in is pending. The masked public ID stays available for retries until
the user closes the form, changes method, or connects.

After consent a large OAuth grant could exceed the Windows Credential
Manager [2560-byte limit](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw).
The previous test store had no size limit. It now enforces the Windows limit.
Large grants use separate entries with an index written last. A Windows
check with temporary synthetic credentials reproduced the failure at
4475 bytes and verified round trips at 2560, 4475, and 13205 bytes after
the change. Tests cover a failed replacement, restart and disconnect.

## Music sources

The old site list only gated viewer requests. The two switches now control
new manual imports and searches too. Loading and saving settings normalizes
the previous domains, keeps both YouTube aliases together and preserves an
explicit opt-out. A saved playlist remains intact. The portable smoke test
loads its offline recording as a saved playlist and checks that adding the
same loopback URL as a new import fails.

## Stop-list titles

Link rules used to display the raw URL, making tracks hard to identify.
The rule and removal key remain the original URL. The player stores the
title separately when blocking playback or adding a known track. Older
entries can use the current song, cache, queue, history or playlists.
Opening the sheet also resolves unknown public YouTube and SoundCloud
tracks via oEmbed. A late reply cannot restore a removed rule.

Rust tests check URL aliases, rollback and persistence. Dock tests check
lazy lookup, word filters, the URL tooltip and removal by the original key.

## Verification

Rust tests cover legacy settings, disabled search and rejected links before
network I/O. Node tests cover the two output selectors, confirmation, source
edits, dialog navigation and scroll retention. An isolated Edge run checked
the dock at widths from 300 to 1300 pixels with simulated OBS and Twitch data.
