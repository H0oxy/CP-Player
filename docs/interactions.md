# Requests and personal music

## Viewer controls

For Channel Points the widget keeps playing music visible during
validation. Its first event is the matched track or a generic decline.
The original query stays private. A server test polls before and after
the decision and compares the card ID and metadata with the queue.

A history action resolves the recorded row by its ID and player instance.
The heart toggles a library like. The block icon adds or removes the
canonical song URL. A separate keyword block can still reject the song.

Hover over a row or focus its cover to reveal Play. Touch screens show
Play directly. Jam sits immediately before the block button. Rows without
a track URL have neither action.
Play starts a fresh manual entry subject to the source and blocklist rules.
The current song can keep playing while the selection loads. Switching
preserves an interrupted request and never repeats a redemption decision.
Jam opens recommendations for the recorded song even when playback is idle.
The same controls work in [stream history](airtime.md#counting-music).

Selecting a viewer in the queue or history offers a time limit in minutes
or an indefinite restriction. The blocklist lets the owner reverse either
choice. Restrictions affect new requests. Removing existing requests
remains a separate action. A zero expiry means a permanent block. Timed
entries expire by wall clock, including while Luma is closed.

- Prefer Twitch user ID when available on both sides. Historical rows
  without an ID fall back to a case-insensitive name.
- Donations use the display name for that service. Names can change or
  be shared. A manually entered name covers all providers.
- Recheck restrictions when committing a request after a slow lookup.
  A rejected points request follows the usual refund path for eligible
  rewards. A donation cannot be reversed by blocking a name.

The dock estimates wait using the remaining playing time and durations
ahead of each request. Pauses, reconnects and missing durations can leave
an estimate unavailable. Manual skips and priority changes move the ETA.

## Roulette

Chat and roulette are independent settings. Select a nonempty personal
playlist and enable points, donations or both. For points, select a linked
reward or use the trigger as the entire request. A dedicated reward may
omit the text field. For donations the whole trimmed message must match
the trigger, ignoring case. The service, currency and amount must qualify
under the [donation rules](donations.md).

Each spin excludes disallowed sources, blocked tracks and queued songs.
It prefers tracks outside the selected history of up to 100 songs, using
recent songs only if no other eligible option remains. The winning link goes through
the standard request pipeline. A missing playlist or an empty eligible
pool rejects the request.

Channel Points roulette has its own access rule, independent of chat.
Check the redeeming Twitch ID before looking up the selected link, including
on recovered purchases. A failed or denied check uses the normal refusal
and eligible refund path. Donations remain subject to provider rules.
Their display names cannot establish Twitch identity.

## Optional Twitch chat

Save the enabled commands before signing in. Finish pending points
requests before signing out of a previous login. The new login asks for
[Twitch chat permissions](https://dev.twitch.tv/docs/chat/authenticating/)
only if commands are enabled. EventSub uses a separate connection so
missing chat permissions do not interrupt reward delivery. Responses use
the broadcaster account and [reply to the triggering message](https://dev.twitch.tv/docs/chat/send-receive-messages/).

Configure up to 24 exact command names, their enabled state, access,
cooldown and response. The owner can use all enabled commands. Choose
everyone, followers, VIPs, subscribers, subscribers and moderators (the
legacy `subs` option), moderators or broadcaster. Skip defaults to
moderators and the owner.
Commands can report a track, its public link, the next three request
titles or the caller's next Twitch points request. They can also skip or
send a custom response. Available placeholders are `{user}`, `{title}`,
`{artist}`, `{link}`, `{queue}`, `{count}`, `{position}` and `{eta}`.

Chat checks badges locally except for followers. A follower rule uses
[Get Channel Followers](https://dev.twitch.tv/docs/api/reference/channels#get-channel-followers)
with both IDs and checks full 24-hour periods since the returned follow
date. Zero days accepts a current follower. Point rewards lack badges,
so Luma uses the [VIP and moderator endpoints](https://dev.twitch.tv/docs/api/reference/moderation)
or [subscriber endpoint](https://dev.twitch.tv/docs/api/reference/subscriptions)
as needed. Save before signing in again to request only the required scopes.

## Voting to skip

Each skip command can switch from instant skip to voting. The first
eligible vote fixes the [live Twitch audience](https://dev.twitch.tv/docs/api/reference/streams#get-streams)
for the track. The target is the larger of the configured minimum and
the percentage of that audience rounded up. The suggested values are 25%
and two votes. An unavailable or zero viewer count prevents a skip.
The same rules apply to paid requests. A new play or changed interaction
settings reset the ballot.

Previously command cooldowns and a busy reply queue would discard rapid
votes. Distinct Twitch IDs now vote once each, including during cooldown.
The cooldown limits progress replies. A winning vote triggers a skip even
when the previous message just went out. Other channels' shared-chat
events, duplicate message IDs and stale votes are ignored. Tests cover
three votes with nine viewers, offline status and switching songs.

## Endless Jam

Start from recommendations for the current song or a song in history.
Luma adds up to 20 tracks per batch and looks again when five or fewer
personal tracks remain. One lookup runs at a time. Pausing suspends new lookups.
The session retains a rotating seed list and a bounded repeat filter.
Stopping cancels work and clears only this Jam's pending entries.
Refilling during a song keeps its Jam ID so an interruption followed
by a stop also removes that song from the pending queue.
Viewer requests and manually added tracks remain in the queue.
The session ends on exit. Availability depends on the catalogue.

## Verification

Run `cargo test --locked` and `node --test tests/web.test.cjs`. Fixtures cover
moderation identity, aliases, expiry, command permissions and duplicate
delivery, roulette eligibility, Jam refill, ETA and playlist isolation.
They do not place live donations or send Twitch messages.
