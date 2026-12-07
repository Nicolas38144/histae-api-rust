# Push notifications

FCM display text is localized in French, English, Spanish and Italian. Outside discreet mode,
match alerts use the partner's current first name, resolved from the authorized match at delivery. Names are bounded
and control/bidirectional characters removed. Message contents, photos, request replies and
administrator notes never appear in push data or copy. Devices retain the existing opt-out rules.

## User choices

`GET/PATCH /api/users/me/notification-preferences` reads or changes account-wide booleans:
`messages`, `new_matches`, `continuations`, `photos`, `reminders`, `account_security` and `discreet`.
Categories default to enabled and discreet display defaults to disabled. PATCH updates only supplied
fields, so one device does not overwrite another device's unrelated choices. Device permission,
registration and existing opt-outs remain independent; changing a category never registers a device.
The account is locked and its current active status rechecked before a write, preventing a request
started before account erasure from recreating deleted preferences after erasure commits.

| Category | Types / Android channel |
| --- | --- |
| `messages` | `new_message` / `histae_messages` |
| `new_matches` | `new_match` / `histae_matches` |
| `continuations` | `continuation_requested`, `conversation_continued` / `histae_continuations` |
| `photos` | `photos_revealed` / `histae_photos` |
| `reminders` | `first_period_ending`, `match_expiring` / `histae_reminders` |
| `account_security` | `new_session`, `data_request_replied`, `support_case_updated` / `histae_account` |

`GET/PUT /api/matches/{id}/notification-preferences` reads or replaces a private participant mute.
PUT accepts `muted` and `muted_until`: false/null unmutes, true/null mutes indefinitely, and true
with a future timestamp mutes until that instant (at most 31 days). Only the requesting participant can read or change
their choice on a currently authorized match; the partner is never notified. Expired mutes read as
inactive. A conversation mute suppresses all its match alerts on all devices, regardless of category.

Enqueue and delivery share the same preference predicate. Disabled categories and active mutes do
not create push jobs, preventing replay of muted-period events. Existing jobs recheck current
choices before sending. Inbox events, SSE, unread counters and messages remain independent.
Discreet mode omits the partner's first name at delivery and uses the existing four-language generic
copy; routing data never gains display names or message text. Already accepted provider alerts
cannot be recalled. There is no scheduled quiet-hours feature.

Both tables cascade on erasure; account anonymization also clears account preferences. Data exports
include stored account choices and paginated conversation mutes. Android channel IDs are wire values. The OS and device preferences control display.

| Type | Trigger | Mobile destination |
| --- | --- | --- |
| `new_match` | Reciprocal like creates a match | Conversation |
| `new_message` | A new, still unread incoming message | Conversation |
| `match_expiring` | Confirmed chat has seven inactive days left | Conversation |
| `continuation_requested` | Partner chooses to continue; recipient has not chosen | Conversation |
| `conversation_continued` | Both choices are confirmed | Conversation |
| `photos_revealed` | Photo sharing changes to mutual | Conversation/photo choices |
| `first_period_ending` | One reminder within two hours of the first 24-hour deadline | Conversation |
| `data_request_replied` | A public status update, a public reply, a team message or a newly available assisted export | The owner’s request or its thread |
| `support_case_updated` | A public reply or status update on a signed-in owner’s support case | The fresh owner-scoped support case |
| `new_session` | A new refresh-token family opens while another push device exists | My sessions |

There is no advertising-credit notification. Before the first period ends, continuation is not
yet available: its reminder explains that the choice comes afterwards.

## Delivery and isolation

Business writes enqueue on the same PostgreSQL transaction. Replayed choices do not notify again.
Match maintenance schedules the bounded reminder batches; `reminded` contributes to workload counts.
The outbox rechecks access, blocks, deadlines, choices, grant version and request/session state.
Withdrawn/replaced photo grants and superseded choices cannot revive queued alerts. Existing message
read checks remain. New lifecycle/security alerts, including request replies,
are retained for at most one day; the first-period reminder expires at its match deadline.
Casework alerts use generic copy. A support alert expires at the case deadline or after one day,
whichever comes first. Delivery checks that it still represents the latest update. Assisted export
alerts expire with the grant, and status-only alerts require the request to still have that status.
FCM/APNs storage is capped at one day and at the earliest notification, match or recipient-session
deadline. New-session alerts also respect the opened session's deadline, using
[Android TTL and APNs expiration](https://firebase.google.com/docs/cloud-messaging/customize-messages/setting-message-lifespan).
Alerts already accepted by the provider cannot be recalled by these database checks.

New-session alerts exclude the new family, both when scheduling and sending. Refresh rotation does
not create them. Session/account revocation and device removal invalidate pending deliveries.
Names stay outside routing metadata. Consumers should reread the resource under the current session when using a routing ID.

## Deploy and verify

Configure FCM with the [API settings](../development/configuration.md#groupes-de-variables).
Deploy the API, outbox and maintenance on a compatible PostgreSQL schema. The sender
must have access to the configured Firebase project.

Use the [disposable PostgreSQL launcher](../../tests/README.md#postgresql-isolé) with
`notifications_postgres`, `matches_inactivity_postgres` and `account_erasure_postgres`.
These suites cover expiry, new-session exclusion, notice deduplication, preferences,
grant invalidation and casework access. A real device test verifies provider and
operating-system delivery separately.
