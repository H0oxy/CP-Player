# Spotify links and catalogue

Luma uses Rust for metadata, matching, progress and authentication.
The [spotDL matcher](https://github.com/spotDL/spotify-downloader/blob/master/spotdl/utils/matching.py)
inspired the selection criteria. Luma has no spotDL process, Python
runtime dependency or shared Spotify app credentials.

## Import by link

Paste a track, album or playlist into the ordinary playlist field.
The queue accepts a single track. Full open.spotify.com URLs, locale and
embed paths, and Spotify URIs are supported. A short spotify.link or
spoti.fi address must redirect directly to a supported resource.
Inspect the redirect header without following it. Rebuild catalogue URLs
on fixed hosts from the resource type and 22-character ID.

Without a connected account, read one public embed for the supplied
link. Connected imports also try this view once if the catalog returns
403 or 404. Validate the entity identity and read only displayed song credits,
IDs and durations. No audio previews, cookies or authenticated sessions
are used. This is a best-effort public view. Its format can change and
a long playlist can expose only a subset. The panel flags this case.
Opening text search in the Spotify website also works without configuring
an app. Copy the desired link back into Luma.

## Connected mode

Register a [Spotify Web API app](https://developer.spotify.com/dashboard)
with the exact redirect URI `http://127.0.0.1:48937/callback`. In the
music settings, open Spotify and enter the app Client ID. The browser
asks for permission to read private playlists. See the [access tiers](https://developer.spotify.com/personal/documentation/web-api/concepts/access-tiers)
for account requirements and [playlist items](https://developer.spotify.com/personal/documentation/web-api/reference/get-playlists-items)
for availability. Some Spotify playlists are visible in the public player
even when the API does not return their contents.

Authorization code with PKCE uses a temporary IPv4 loopback listener.
Check the callback host and a single-use random state. Keep the access
token and verifier in memory. Store the client ID and refresh token in
Windows Credential Manager scoped to this installation. A single refresh
serves concurrent lookups. A transient failure leaves the login intact.
Disconnect cancels an active import and invalidates the session.

Built-in search returns up to ten track results. Collections use paginated
Web API requests. A missing, local or non-track item counts as skipped.
Both modes use the ordinary 500-item import limit.

### Public links failed after connecting an account

The importer previously chose the Web API exclusively when signed in.
An app owner without Premium can get a catalog 403 after a successful
token exchange. A radio playlist can also return 404 without identifying
the playlist type. Both used to break links that worked while signed out.

When either status occurs during a link import, discard any partial API
pages and use the public card alone. If the card is unavailable, keep the
API error. The public request carries no credentials. Keep the saved login
and offer browser search when API search is restricted. Do not retry
rate limits, network errors or token exchange failures through this path.
Loopback tests cover the two statuses, a denied items page, an unavailable
card, rate limiting, redaction and session retention. Panel tests verify
that opening a browser search requires an explicit click.

## Matching and limitations

Each import has an ID, progress and cancellation. The two concurrent
YouTube searches yield results in playlist order. Check the primary
artist, title, version markers and duration. Prefer a matching channel,
official audio and closer timing. Only matched YouTube recordings go into
the normal library or queue. Audio analysis and playback use that actual
recording, which can differ from the Spotify edition. Recheck the target,
source settings and block list at commit. A nonempty destination gets a
new collection. Repeated recordings follow normal deduplication.

No Spotify stream is downloaded or processed. Review [Spotify developer
terms](https://developer.spotify.com/terms) and [platform policy](https://developer.spotify.com/policy)
before distribution. Public embed metadata is outside the documented
Web API contract.

Run `cargo test --locked --jobs 1 --bin luma server::spotify` and
`node --test tests/spotify.test.cjs`. The separately ignored
`three_public_link_types` check makes three unauthenticated live metadata
requests. The OAuth tests use an isolated loopback fixture.

## Optional desktop Mix export

Timing export is independent of the Web API connection. The Smart mix
planner runs directly on YouTube and other decoded stereo recordings
even when this extension is absent. See [beat transitions](crossfade-selection.md#centered-bass-exchange).

Install [luma-mix.js](../spicetify/luma-mix.js) in the Extensions directory
of a compatible Spicetify profile and enable it for that profile. The
extension uses the desktop client's undocumented PlaylistMixingAPI, also
used by [Mix Tools](https://github.com/jeroentvb/spicetify-mix-tools/blob/main/src/services/mix.ts).
Client updates can break it. Test unsupported versions in a separate
profile with an isolated interface directory.

1. Open a readable mixed playlist in the desktop app. Its menu can copy
   a Luma Mix or request a JSON download. Some clients disable downloads.
   Copying replaces the clipboard. Neither action modifies the playlist.
2. Paste the copied JSON into the playlist add field in Luma, or select
   Spotify and import the file. The panel accepts up to 1 MiB and 2,000
   tracks per Mix. Ordinary catalogue links retain the 500-item limit.
3. Review the matched pairs in Smart mix. A transition can use a manual
   or automatic cue, or fall back to local measurements.

The export contains track credits, IDs, durations, overlap times, row
speeds, beat matching and an optional preset identifier. Try saved timing
first and automatic timing when unavailable. Never export credentials,
audio, stream links or the raw client response. An unsupported row breaks
the pair. Preserve order and match IDs and adjacent original slots after
deduplication and missing recordings. Toggling Smart mix restores this
order without a second scan.

A reference is an optional candidate. Compare it to the local render at
400 ms and one second. Protect vocal cues and verified beat alignment.
Reject changed speeds, a duration mismatch over two seconds, or cuts over
24 seconds. Use the exit relative to the end of the actual recording.
Halve an excessive overlap to fit the device budget of at most 12 seconds.
For automatic synchronized pairs, look for shared accents in the full
buffers when a short cut alone lacks enough beats. Allow a phase change
of up to 0.5 s on the outgoing cue and one third of a second on the
incoming cue. Keep manual timing out of that search. Avoid trimming a
second musical fade on an already cropped excerpt, but keep the silence
gate. The preset ID is metadata. Luma selects the gain, bass and filters based
on the local PCM. A fallback recording or a different neighbor invalidates
the live reference. No service is contacted to plan a YouTube-only mix.

An earlier exporter unnecessarily checked edit ownership and capped Mix
at 500 tracks. This prevented reading an open 840-track mix. A simulated
read-only playlist now exercises pagination, 839 transition lookups,
clipboard transfer and the panel. Rust fixtures cover timing validation,
large playlists, storage, reordering and the device and preview clocks.

For a local check, set `LUMA_MIX_FILE` to an exported file and run
`cargo test --locked --bin luma inspect_desktop_export -- --ignored --nocapture`.
It runs the parser and the playlist engine with temporary, synthetic
locations. An isolated Windows desktop test with Spotify 1.3.13 and
Spicetify 2.46.7 returned 840 tracks with 837 transitions. Two adjacent
pairs were missing and 200 were marked beatmatched. The local check
kept 830 distinct IDs and 818 original neighbors with timing. Actual
YouTube availability, versions and measured alignment can reduce this
count further. This test does not write to the user's library.
