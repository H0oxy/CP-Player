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

## Cover links and Jam

The OBS dock may not open a new browser tab. The main cover sends the
player instance and entry ID to `open_track`. Luma opens the current
HTTP(S) page in the system browser. The desktop action ignores URLs in
the command and refuses a stale entry or a URL containing credentials.

Jam requests a YouTube mix or SoundCloud recommendations for a public
track on an enabled source. The extractor reads up to 80 entries per lookup
and the dock shows up to 50 songs. A short list can trigger one more
lookup, using the YouTube music mix or the first SoundCloud result.
An optional lookup can use up to ten seconds of the search budget.
The server times out after 32 seconds. The search uses the configured proxy.
No browser cookies or private sharing tokens are needed.

Results use the same eight-search, five-minute cache as title searches.
The dialog stays attached to the named seed when playback advances.
Adding a selection uses server metadata in display order. A batch checks
the current source settings, blocklist and destination. The default adds
temporary manual entries. A playlist selection specifies its ID and uses
one library write. Deleting the target cannot redirect the batch to another
list or to the queue. Each destination keeps its own check marks.

Tests cover aliases, live and private tracks, stale actions, opening a
second search, a 50-song batch, blocked rows and retrying a partial batch.
The bundled yt-dlp returned 79 YouTube recommendations and 50 SoundCloud
recommendations in sample lookups. Availability and ranking vary by track.

## Viewer requests and My queue

The dock used to group manual songs with viewer requests. A long mix
could leave new requests waiting behind dozens of songs. The engine now
places requests ahead of queued manual songs and exposes separate lists.
Each list supports reordering by entry ID. Trash buttons replace the
overflow controls. Clicking the title still opens the other actions.

Bulk removal confirms a snapshot of viewer entry IDs. The server checks
the player instance and removes only matching requests still waiting.
Current playback, pending checks, new requests and manual songs survive.
Engine and dock tests cover both lists, stale confirmations, request
accounting, removal and reordering.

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

## Removed requests and widget motion

- Removing a queued request could still show its acceptance after an earlier
  card finished. The widget had its own backlog and received no cancellation.
  Send one sequenced removal per batch with only local entry IDs. Prune
  obsolete cards from replay, update groups and keep newer requests.
  Server and browser tests cover single removal, clearing a snapshot, replay,
  active groups and pending groups.
- Island, Mist and Glass switched from pending to declined without motion
  because the order ID stayed the same. In mini mode, pausing also kept the
  same layout. Animate the status change and show a pause badge only on
  an actual pause. Orbit, Ticket and Cassette now animate visible request
  details when their usual artwork is hidden.
- Checked nine themes in cover, mini and clip layouts in Edge with synthetic
  events. All 27 combinations showed an acceptance, an in-place decline,
  pause, resume and a track change. With transitions off no arrival effect
  ran. This fixture checks browser animations, with no live OBS capture.

## YouTube sign-in challenge

The player used to print the full extractor instructions, retry the same
lookup and advance through several songs before pausing. Treat an explicit
YouTube bot check as a session issue. Skip automatic retries, retain the
existing SoundCloud match rules and keep the result out of the permanent
track failure cache. A cold YouTube start defers new YouTube preloads.
If there is no replacement or pending viewer order, pause on the affected
personal song, preserving the queue and position. Play tries it again.
Skip advances once.

The local panel offers sign-in only after a verification challenge with no
usable alternate. When a clicked song is still being prepared, keep playing
its predecessor and retain the selection separately. Bind the retry to the
player instance, entry and challenge. Recheck all three after the Windows
picker and the lookup. A late reply cannot replace a newer selection.

The bundled yt-dlp can use an explicitly chosen browser or a YouTube-only
Netscape export selected in the native Windows picker. The browser option
can read cookies for the whole profile. For a limited export, follow the
[yt-dlp FAQ](https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp).
The helper writes its jar on exit, so only a temporary copy is passed to it.
No cookie, profile path or file path is accepted from the panel. Discard
helper diagnostics and private headers. Only a public or unlisted result
for the exact canonical video is accepted. See the [account risk warning](https://github.com/yt-dlp/yt-dlp/wiki/Extractors#exporting-youtube-cookies).

Permission is for one lookup by default. The optional session keeps a
browser name or export path in memory. Disconnect under Music sources,
change proxy, or exit Luma to clear it. Even with session permission, try
guest access first. Preloads, analysis, searches and viewer requests never
receive this permission.

The `youtube_verification` tests cover the diagnostic, retry and skip,
lookahead, standby catalogue failures and viewer refunds. The
`youtube_signin` and panel tests cover consent, stale choices, browser
allowlisting, local origin checks, export isolation and header filtering.

## Twitch sign-in recovery

- **Symptom** A saved login could be rejected on startup. A generic
  invalid-login notice alone does not distinguish an expired grant from
  a failed exchange.
- **Cause** A cancelled caller could drop a refresh after Twitch consumed
  its single-use token. A rejected Helix operation also caused a refresh
  even with valid access. The old validator required the separate read
  permission even though the management scope covers both operations.
- **Fix** Complete and persist one rotation independently of the caller.
  Wait for it before logout or shutdown, including during initial login.
  Validate at startup, hourly and around expiry. Check a Helix 401 before
  spending a grant. Retry temporary credential read and service failures.
  Confirmed invalid grants and revoked access still require consent.
  See [device authorization](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/),
  [validation](https://dev.twitch.tv/docs/authentication/validate-tokens/)
  and [scope definitions](https://dev.twitch.tv/docs/authentication/scopes/).
- **Verification** Local endpoints test cancellation during the exchange,
  a new process reading the replacement, management-only permissions,
  denial of a single operation, explicit revocation and ambiguous failures.
  The tests use a private credential backend.

### Confidential Twitch apps stuck on sign-in

- **Symptom** The first device login worked but a later launch kept
  retrying and disabled the sign-in button. A refresh returned HTTP 400
  with `missing client secret`.
- **Cause** Device authorization supports both client types. The player
  only sent the public-client fields during [token refresh](https://dev.twitch.tv/docs/authentication/refresh-tokens/).
  A retry could never supply the missing field.
- **Fix** End automatic retries on a recognized client configuration
  error, keeping the grant intact. Show a masked repair field only when
  Twitch requests or rejects the secret. For the user's own Confidential
  app, save the secret separately in Windows Credential Manager, bound to
  the installation and Client ID. Send it only during refresh. Switching
  to Public and submitting the empty field removes it. Logout and a client
  change clear it too. Never return the value to the panel, include it in
  settings or echo the OAuth error body. Network failures still retry.
- **Verification** Local OAuth fixtures cover a missing secret, a wrong
  one, rotation, restart, the next expiry, stale commands and switching
  clients. The panel test checks that the field clears after submission.

### Clicking the current playlist cover restarted playback

- **Cause** The cover always sent `pl_play` and the highlight only checked
  the URL, even when another playlist or a viewer owned the current song.
- **Fix** Match the player instance, playlist origin, list ID and URL.
  Toggle pause using the current entry ID. Keep explicit play actions.
- **Verification** The dock test checks pause, resume, upcoming covers,
  a different song, duplicate URLs across playlists and viewer requests.
