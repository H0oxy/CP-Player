# Requests and personal music

## Viewer controls

For Channel Points the widget keeps playing music visible during
validation. Its first event is the matched track or a generic decline.
The original query stays private. A server test polls before and after
the decision and compares the card ID and metadata with the queue.

A history action resolves the recorded row by its ID and player instance.
The heart toggles a library like. The block icon adds or removes the
canonical song URL. A separate keyword block can still reject the song.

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
It prefers tracks outside the selected recent history, using recent songs
only if no other eligible option remains. The winning link goes through
the standard request pipeline. A missing playlist or an empty eligible
pool rejects the request.

## Optional Twitch chat

Save the enabled commands before signing in. Finish pending points
requests before signing out of a previous login. The new login asks for
[Twitch chat permissions](https://dev.twitch.tv/docs/chat/authenticating/)
only if commands are enabled. EventSub uses a separate connection so
missing chat permissions do not interrupt reward delivery. Responses use
the broadcaster account and [reply to the triggering message](https://dev.twitch.tv/docs/chat/send-receive-messages/).

Configure up to 24 exact command names, their enabled state, access,
cooldown and response. The owner can use all enabled commands. Subscriber
access also admits moderators. Skip defaults to moderators and the owner.
Commands can report a track, its public link, the next three request
titles or the caller's next Twitch points request. They can also skip or
send a custom response. Available placeholders are `{user}`, `{title}`,
`{artist}`, `{link}`, `{queue}`, `{count}`, `{position}` and `{eta}`.

Cooldowns apply per command across viewers. A global 1.6 second limit
and a bounded queue suppress bursts. Other channels' shared-chat events
and recently handled message IDs are ignored.

## Endless Jam

Start from the current song's recommendations. Luma fills up to 20
personal slots per batch and looks again when five or fewer personal
tracks remain. One lookup runs at a time. Pausing suspends new lookups.
The session retains a rotating seed list and a bounded repeat filter.
Stopping cancels work and clears only this Jam's pending entries.
Viewer requests and manually added tracks remain in the queue.
The session ends on exit. Availability depends on the catalogue.

## Verification

Run `cargo test --locked` and `node --test tests/web.test.cjs`. Fixtures cover
moderation identity, aliases, expiry, command permissions and duplicate
delivery, roulette eligibility, Jam refill, ETA and playlist isolation.
They do not place live donations or send Twitch messages.
