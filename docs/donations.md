# Music requests from donations

## Setup and rules

Open **Settings → Viewer requests → Donation requests**. The Russian dock
calls this **Заказы за донаты**. Receiving payments is off on a fresh install.
The player only consumes notifications. It cannot charge, reverse or refund
a payment. Disclose the channel's own handling of unavailable songs before
accepting requests.

1. Choose how to recognize a request. The default accepts a leading music
   URL or a separate command word followed by a title or a link. The default
   word is `!трек` in Russian and `!song` in English. It is case insensitive. Command-only mode requires a
   command. Clearing the prefix in combined mode accepts plain messages.
   With no text, the event must contain an eligible structured music link.
2. Choose a minimum and optional maximum for each currency. Both bounds
   are inclusive. Blank maximum means unlimited. Use the original three-letter
   currency, even when a service supplies a converted amount. Comparison uses
   integer units with four places after the decimal point. No exchange rate
   is used. A fresh configuration accepts RUB 100 and above once enabled.
3. Preview a message in the Check tab. This runs the actual currency and
   message rules and the initial URL check without requesting media.
4. Configure one or more sources, enable reception and check their individual
   states in Services. Disabling reception closes the live subscriptions.
   Removing a local credential does not revoke the provider's grant.

## Providers

- [DonationAlerts](https://www.donationalerts.com/apidoc) uses a user-registered
  client and an implicit OAuth grant for profile and donation subscriptions.
  Copy the redirect URI exactly from the panel. The dedicated loopback
  callback clears the fragment before posting the token locally. The server
  checks a single-use random state valid for ten minutes. A disconnect invalidates
  pending sign-in and clears credentials after any active callback. The player obtains
  the user's socket token and signs the private donation channel.
- [DonateX](https://donatex.gg/api-docs/authentication) defaults to a public
  OAuth client using the authorization code grant and PKCE with S256.
  Register the exact return address shown in the player, normally
  `http://127.0.0.1:8735/donations/donatex`. Select **Публичное (PKCE)**
  and **Оповещения и вебхуки**. Paste only the Client ID. The player requests
  `openid offline_access donations.subscribe` for the
  [live subscription](https://donatex.gg/api-docs/realtime).
  It checks the single-use state, exchanges the code on the backend, and
  stores the access and refresh tokens in Windows Credential Manager.
  Before reconnecting with an expiring access token, the player rotates
  both tokens. If Windows cannot save the new pair, the session keeps using
  it and retries the write with a delay of 2 to 60 seconds and once on exit.
  The Services tab warns while the pair remains unsaved. Signing out or
  replacing the connection cancels the retry. A permanent write failure can
  require another sign-in after restart.
  A personal external token remains an alternative with full
  account access. The subscription does not change public online status.
  Music links can come from the dedicated field. Reruns and unsafe events
  are excluded. The **Принимать тестовые донаты** switch under Services →
  DonateX is off by default, including for settings from earlier versions.
  It accepts new `DonationCreated` events with the boolean `isTest` flag
  while donation requests are enabled. A test can play on stream and sends
  ordinary widget notifications. It uses the same limits, moderation and
  priority as real requests. The dock marks it as a test in the queue and
  history. Separate receipt IDs prevent a test from suppressing a real
  payment. The switch does not enable tests for other sources.
- [Donatty](https://developers.donatty.com/realtime/) uses a scoped secret key
  for a Centrifugo HTTP stream. Only native payments are handled. This avoids
  importing a linked DonationAlerts feed twice. Pending moderation is held
  in memory for up to 128 events per connection. Only approved or unmoderated
  content is eligible. See [event formats](https://developers.donatty.com/structures/donation-events/).
- DonatePay groups [donatepay.ru](https://donatepay.ru/page/api) and
  [donatepay.eu](https://donatepay.eu/page/api) in one card. Paste the API
  key in the matching domain. Both can run at once. Each key stays with
  its own domain and the existing EU key remains valid. Put the request
  in the donation comment.
- [Donatello](https://donatello.to/panel/doc-api) requires an active API key.
  Luma tries to connect to the widget channel using the saved key. Look for
  **WebSocket** in the service card. If the card still shows **API polling**,
  create a [separate alert widget](https://donatello.to/panel/alert-widget).
  Disconnect the saved key and paste the full widget URL in the key field.
  Keep the link private and use a different widget for OBS.
  Put the request in the message. Add UAH under Rules for hryvnia donations.
- Other platforms require a trusted local forwarding bot. Confirm the
  payment directly with the platform before forwarding it. Do not expose
  the local player port to the internet.

Windows Credential Manager scopes credentials to the service and installation
path. A DonateX grant larger than 2560 bytes uses multiple protected entries.
The player stages the new pair separately and updates its index last.
Disconnecting removes both active and staged entries. Existing single-entry
credentials remain readable. Use the same folder for upgrades. A moved folder, expired grant or revoked
credential can require reconnection. There is no shared application secret.

## Live delivery and recovery

Wait for **Connected** before accepting orders. Each new session starts
with a live subscription or a snapshot of the latest records. The snapshot
does not submit orders. Errors exclude provider responses and request URLs.
Disconnecting cancels any in-flight request or delay.

The original DonatePay reader waited up to 16 seconds before seeing a
payment. Both domains now use the same Centrifugo reader as DonationAlerts.
Luma reads the account ID from `/api/v1/user`, requests a connection token
from `/api/v2/socket/token` and signs the private `$public:<user ID>` channel
for this connection. The app does not fetch payment lists while subscribed.
Only donation notifications with a positive numeric ID qualify. The amount
is `vars.sum`, the sender is `vars.name` and the request is `vars.comment`.
The receipt includes the domain and a notification prefix to keep old
transaction numbers distinct. After a disconnect, `/api/v1/notifications`
resumes after the last known ID. With no ID yet, the first fallback
response sets a baseline. Donations during a gap can then be missed.
The fallback waits at least 16 seconds between v1 requests.

Donatello previously checked the list every 15 seconds or the widget every
second. Luma now opens the widget's Socket.IO connection after establishing
the initial donation history. The widget integration is best effort. With
an API key, the reader uses `/api/v1/me` and, if needed, the owner's public
Donatello page. It accepts a single consistent internal ID from tier and
post metadata. With a private URL of the form
`https://donatello.to/widget/<id>/token/<key>`, it tries the widget page
first. Redirects are disabled. The socket URL never includes the key.

An event for the matching owner wakes the authenticated reader. Only the
API can supply payment details and create a receipt. Bursts coalesce, with
a follow-up check after one second if the latest ID has not changed.
Quiet sockets get a reconciliation check after 60 seconds. If the channel
is unavailable, list checks resume every 15 seconds. A configured widget
can also wake the reader via `/info` during that outage. Rate limits and
network errors can delay these checks.

Donatello reads `/api/v1/donates` with the `X-Token` header. The first page
is newest first. The reader matches overlapping `pubId` values between
polls, then submits new records oldest first. Earlier versions lost the
51st donation in a burst. When the total shows more unread records,
Luma retrieves the oldest outstanding page first and commits one page at
a time. A changed total during recovery triggers a retry.
Unpublished, banned and subscription records do not trigger requests.
The sender is `clientName` and the request is `message`. Both feeds keep
the reported currency and share the dock's limits and receipt history.

## Local bot

Send JSON to the URL shown under Other service, normally
`http://127.0.0.1:8735/api/donations/incoming`. Use POST with headers
`Content-Type: application/json`, `X-Luma: 1` and
`Authorization: Bearer <secret>`. Configure the same random secret of at
least 32 characters on both sides. Never put it in a query string.

```json
{"id":"platform/unique-id","username":"Alice","amount":"150.00","currency":"RUB","message":"!трек Artist Song"}
```

Check the JSON response. An accepted event has entered track validation.
A duplicate or a rule mismatch has `accepted` set to false. An error
has `ok` set to false. Use a stable identifier with a platform prefix for
every retry. The bot is trusted to report the correct amount and event ID.

## Delivery, queue and history

Connections retry automatically. The live adapters do not import historical
payments. Disconnected intervals can lose events. A bounded local receipt file
keeps the most recent 4096 submitted IDs across restarts. A receipt records
submission. Playback may still be pending. If history or the receipt file
cannot be read, the dock shows a warning. A new request or a status check
retries the read. A local bot can retry with the same ID after recovery.

On a normal exit, the player stops intake and records buffered, checking,
queued and playing donations as **Interrupted**. These entries follow the
usual 200-row history limit. Luma does not replay them on restart. A crash
or a storage failure can still lose in-memory work. Check the provider
dashboard after an interruption. Only the provider can handle refunds.

Accepted requests use the same source, stop list, duration, likes and views
policy as points requests. By default donations are inserted ahead of waiting
requests in the order received. A playing viewer request is not interrupted.
The playlist interruption switch and manual queue controls still apply.
No donation is part of Twitch redemption accounting. The dock history shows
the service, amount and currency. The public widget receives ordinary song
and requester information.

## Checking a sample in the dock

The original rules preview only checked the sample payment. Its response
could be below the visible area and it never sent a widget event.
**Test rules** now displays progress and a visible result without adding a
track. **Test request** first checks the same sample and then submits the
extracted query through the local rehearsal flow. The track still has to
pass the playback restrictions. This can interrupt a playlist and notify
the OBS widget. It creates no provider receipt or Twitch redemption.

The dock tests check rejected samples, duplicate clicks, a changed input,
successful queueing and track validation failures. The engine regression
test checks the queue, widget, history and absence of Twitch replies.
In an isolated muted portable build with a RUB 21 minimum, a RUB 20
sample was rejected and a RUB 21 YouTube mix URL passed without playback.
Submitting the extracted URL as a test started the selected video. The
widget event feed returned one `received` and one `accepted` event.

## DonationAlerts connects but a YouTube request never appears

- **Symptom** The dock shows a connected subscription, yet a new payment
  produces no status, receipt or history entry.
- **Cause** Both the WebSocket reader and payment parser required the
  [API example](https://www.donationalerts.com/apidoc) event name `donation`.
  [Live event data](https://stimulcross.github.io/donation-alerts/modules/events.html)
  can use `Donations`. The reader discarded this variant before checking the link.
- **Fix** Check the private channel and unwrap the publication in the reader.
  Validate the two known names in the payment parser. Keep the existing
  currency, message, moderation and duplicate checks.
- **Verification** A local fixture rejects a 21 RUB `Donations` event at a
  100 RUB minimum without recording a receipt. At a 21 RUB minimum, two
  deliveries of the same YouTube mix link queue the selected track once. Tests also cover
  the nested `donation` payload, other channels, replies, unknown event names,
  invalid IDs and flagged payments.

## Verification

The local test suite exercises provider-shaped messages, moderation decisions,
duplicate delivery after restart, boundaries, disabled services, wrong bot
credentials, stale callbacks, autosave, queue priority, widget privacy and
history. A cached track fixture exercises the complete local submission path.
A loopback token server checks the DonateX redirect, PKCE verifier,
refresh rotation and restart. Stale or repeated callbacks cannot restore a
disconnected account. Live provider sign-in and payments require an account owner.

DonatePay and Donatello fixtures check first connection, duplicate IDs
across providers, currency limits, unpublished content, receipt recovery,
queue order, private amounts in history and public widget data. Local HTTP
tests cover rate limits, rejected credentials, redirects and response size.
An isolated Windows Portable run saved two synthetic keys while intake
was off. Both connections remained paused after restart. Neither key
appeared in panel responses or player.json. Disconnect removed both keys.

The local Centrifugo fixture checks a signed subscription for each region,
ignores a foreign channel and delivers the same notification twice followed
by recovery. Exactly one request enters the queue per region. Donatello tests
cover private widget URL validation, repeated alerts and 49, 50 and 51
unread records. The loopback Socket.IO test checks the handshake, heartbeat,
foreign events, repeated notifications and disconnect. A local HTTP test
delays a payment until the second read and checks that a burst of alerts
produces only one paid request.
