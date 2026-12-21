# Luma reliability checks

These checks cover the eleven findings reviewed before the Luma 0.8.1 release.
All request tests use local data. No payment or channel action is required.

## Request delivery

| Finding | Failure and fix | Regression check |
| --- | --- | --- |
| 1 | Recording a receipt before reading history could permanently suppress a valid retry. Verify history at intake and record refusals if settings change during handoff. | Corrupt history, submit, restore history and resubmit the same ID twice. Only one submission succeeds. |
| 2 | Exiting ended the worker with accepted requests in memory. Close intake, collect reserved submissions, stop validation and record unfinished payments as interrupted. | Exercise a blocked lookup, a buffered request, a queued song and a playing song. Reopen the history and check for duplicates or Twitch replies. |
| 3 | An open redemption found only by exact ID did not trigger a saved reply. Route the exact result through the same reservation as the open list and EventSub. | Return an empty list, then an open result by ID. Repeat with an early EventSub delivery. Confirm one reply and no new playback. |
| 4 | An unsuccessful credential write discarded a rotated DonateX pair. Keep the active pair in memory, retry persistence and flush on exit. | Fail the credential write, pause requests, restore storage, then disconnect or switch accounts while a write is pending. |
| 5 | A late DonationAlerts callback could restore a disconnected account. Serialize state validation, storage and publication for each connection. | Hold a callback between saving and publication while a second thread disconnects. Check both memory and the credential store. |
| 7 | A transient failure reading receipts left intake blocked for the session. Retry on status checks and incoming requests. Show the problem in the dock. | Restore a damaged journal with an existing ID and confirm that only new IDs are accepted. Check both dock languages. |
| 8 | Offline reward deletion could leave decisions pending. Store reward and broadcaster IDs on new pending rows. Confirm absence in the owner's full reward list before marking a decision unconfirmed. | Test missing, unavailable and mismatched reward lists, then a confirmed deletion. Keep older rows without these IDs eligible for exact lookups. |

The dock shows the latest 200 history entries. Pending Twitch decisions survive that limit on disk.
See [donation delivery](donations.md) for shutdown and retry behavior.

## Startup and OBS

| Finding | Failure and fix | Regression check |
| --- | --- | --- |
| 6 | A second launch could restore stale backup data. Read the port first, acquire the listener before recovery and hold it through the final writes. | Occupy the port and seed a recovery file. Verify that neither recovery nor initial file creation runs. |
| 9 | A settings batch could save only the OBS password and report success. Reject other fields alongside the password except the instance ID. | Compare the settings file, memory and stored key before and after a rejected request. |
| 10 | Bridge installation accepted redirected paths that removal refused. Share path and file checks before both operations and verify installed bytes. | Test a Windows junction with an empty target and with a valid DLL. Also test repeat setup and an unrelated DLL. |

## Playlist metadata

Finding 11 concerned repeated scans and saves under the playback lock.
When a lookup starts and when its result arrives, check the original position
and exact URL. Search by URL only after a move. Skip removed or complete
tracks and fields that did not change. Apply up to 32 immediately available
rows together. A slow next response releases the partial batch immediately.

A one-second timer and the end of the import flush pending changes.
Serialization uses a shared snapshot outside the playback lock. A later
edit invalidates an older snapshot. Shutdown flushes pending changes.

### Local comparison

Medians from three debug runs on the same Windows machine. The playlist
already contained 1,000 URLs with missing durations. All metadata was
immediately available locally. The periodic timer was disabled for the
measurement. The previous implementation used the import logic from 0.8.0.

| Metric | Previous logic | Updated logic |
| --- | ---: | ---: |
| Cumulative lock time | 600.23 ms | 2.96 ms |
| Longest individual lock | 7.93 ms | 0.65 ms |
| Total metadata processing | 603.94 ms | 8.02 ms |
| Metadata saves | 100 | 1 |

The timing excludes catalog requests, initial insertion, audio playback
and OBS. Slow real imports can produce several intermediate saves.
Tests check 1,000 rows, a stalled stream, concurrent playlist edits,
unchanged metadata and a failed write followed by a retry.
