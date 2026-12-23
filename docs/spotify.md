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
