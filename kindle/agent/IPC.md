# Kindle Local IPC v1

The KPM launcher starts a single persistent daemon (`mercury-agent --service`) with `umask 077`. The GTK 2 UI (`mercury-ui`) connects to `/pdata/mercury/mercury.sock`, a mode `0600` `AF_UNIX` / `SOCK_SEQPACKET` socket inside `/pdata/mercury` (mode `0700`, owned by the service UID). The agent holds an exclusive non-blocking `flock` on `service.lock` and verifies the client's effective UID via `SO_PEERCRED`.

Mercury Dev uses `/pdata/mercury-dev/mercury.sock` and its own state, inbox and launcher. The local language preference is independent for each installation. The agent emits stable codes for errors and status, and the UI formats them in the active language. User data such as peer and document names is displayed verbatim. The `batch` field on `file_offer`, `waiting` and `file_preparing` supplies a file count when a batch label is needed.

Each datagram is a single flat UTF-8 JSON object of at most `32,768` bytes. The UI has three seconds to send its initial greeting after the agent accepts the socket. Outbound event writes time out after `300 ms` so a stalled UI cannot hold radio ownership. This local IPC remains protocol version `1`; network transfers use [Mercury File Protocol v3](../../protocol/README.md).

## Envelope and Lifecycle

1. The UI opens a session with `{"v":1,"gen":0,"id":1,"op":"hello"}`.
2. Every subsequent request carries `"v": 1`, a strictly increasing positive `"id"`, and the latest `"gen"` received from the agent. The local preferences and shutdown requests are independent of the discovery generation. The `cancel` and `confirm_export` requests use the current `operation` instead. Unknown fields are rejected.
3. The agent confirms each accepted request with `event: "ack"` echoing `"id"`, then publishes asynchronous state events without `"id"`. An accepted request may later fail with an `error` event.
4. Starting a new discovery scan advances `"gen"` and invalidates prior candidate handles. Unsolicited events always carry `"v": 1` and their producing `"gen"`; clients ignore events from earlier generations.
5. Every `scanning`, `files`, `peers`, `history`, or `recent` event replaces the corresponding page rows. Repeated `candidate` events within a scan update their existing row rather than appending duplicates.
6. An active handoff, file exchange, or export has its own positive `operation` identifier. The agent includes it in the corresponding status events and snapshots. A delayed request naming an operation that has ended has no effect. An approved batch keeps the same operation between files.

## UI Requests (`op`)

The [request parser](src/ipc.rs) validates the following fields.

| `op` | Additional Fields | Behavior |
| --- | --- | --- |
| `hello` | *(none; `gen: 0`)* | Initial handshake; triggers a full state snapshot and overlay sync. |
| `services` | `service` (`"wifi"`, `"bluetooth"`, or `"export"`), `enabled` (bool) | Updates persisted standby/export preference. |
| `language` | `language` (`system`, `en`, `zh-CN`) | Save the preference and republish the effective locale, restarting the share watcher if needed. |
| `check_update` | *(none)* | Check the official Kindle source and request English notes on demand. |
| `install_update` | `version` | Confirm the exact offer sent to this UI. Recheck the source and require an idle reader before closing and installing. |
| `overlay` | `enabled` (bool) | Enables or disables `mercury-share` and saves the preference. |
| `discover` | *(none)* | Starts or refreshes automatic nearby discovery. |
| `select` | `row` (u64) | Selects a discovery candidate for pairing/connect or as a pending export recipient. |
| `pin` | `code` (6 ASCII digits, preserving leading zeros) | Submits the pairing PIN for the active connection (zeroized in memory; never logged or persisted). |
| `history` | `page` (0-based) | Requests a 15-row page of local transfer history. |
| `clear_history` | *(none)* | Clears local transfer history records only (does not delete files). |
| `delete_received` | `receipt` (u64), `page` (0-based) | Deletes a verified received file referenced by a history receipt and refreshes `page`. |
| `inbox` | `page` (0-based) | Requests a 15-row page of top-level reading documents in `/mnt/us/documents/Mercury`. |
| `delete_inbox` | `row` (u64), `page` (0-based) | Deletes a selected file from the current `inbox` page and refreshes `page`. |
| `auto_receive` | `peer` (64-hex peer ID), `enabled` (bool) | Toggles auto-receive for a pinned peer and refreshes paired page `0`. |
| `preview_pages` | `first` (1-based), `serial` (u64) | Requests up to nine local thumbnails for the reserved share. Supersedes the previous request regardless of scan generation. Zero releases the previews. |
| `send_export` | Optional `pages` (hex mask) for a notebook or PDF, or `mode` (`"book"` or `"summary"`) for reflowable books | Starts local PDF conversion for the pending share and recipient. Omitting the mask sends the whole document. |
| `confirm_export` | `operation` (from `export_warning`), `allow` (bool) | Confirms or cancels sending the identified PDF after a conversion warning. |
| `browse` | `page` (0-based) | Requests a 16-row page of the current directory under `/mnt/us/documents`. |
| `open_dir` | `row` (u64) | Enters a directory handle from the current browse page and returns page `0`. |
| `up` | *(none)* | Navigates to the parent directory under `/mnt/us/documents`. |
| `toggle_book` | `row` (u64) | Adds or removes a file handle from the persistent outbox draft (max 64 items, `<= 1 GiB`). |
| `outbox` | `page` (0-based) | Returns a 16-row page of the saved outbox draft. |
| `remove_selected` | `row` (usize), `revision` (u64) | Removes one item from the outbox draft only (requires matching `revision`). |
| `send_selected` | `peer` (peer ID), `revision` (u64) | Sends the outbox batch over the active trusted session. |
| `send_to` | `row` (u64), `peer` (peer ID), `revision` (u64) | Connects to a trusted discovery row and sends the outbox batch after identity verification. |
| `send_book` | `row` (u64) | Sends a single file handle from the current browse page on the active session. |
| `accept`, `reject` | `transfer` (string from `file_offer`) | Accepts or rejects a pending incoming transfer or batch offer. |
| `cancel` | `operation` (from the active handoff, export, or file event) | Cancels the identified operation while it is active. |
| `disconnect` | *(none)* | Closes the active session and returns to nearby discovery. |
| `paired` | `page` (0-based) | Requests a 16-row page of paired peers. |
| `rename` | `name` (string) | Updates the local device's advertised display name only. |
| `forget` | `peer` (64-hex peer ID) | Queues or retries authenticated removal. The peer stays pinned until confirmation. Received files are retained. |
| `shutdown` | *(none)* | Stops services, releases radio/overlay resources, and exits the daemon. |

## Agent Events (`event`)

The [agent](src/app.rs) and its [background tasks](src/app/tasks.rs) emit these events.

| `event` | Additional Fields | Meaning |
| --- | --- | --- |
| `hello` | `version`, `name`, `count`, `revision`, `language`, `locale` | Initial attach snapshot, including saved language and effective locale. |
| `language` | `language`, `locale` | Update existing labels using the effective locale (`zh-CN` or `en`). |
| `update` | `state`, optional `version` and `notes` | `available` supplies the offered version and plain-text notes. Other states are `current`, `busy`, `invalid`, `source`, `kpm`, `failed`, `recovery` and `dev`. Detach invalidates offers and cancels checks. |
| `ack` | `id` | Confirms acceptance of request `id`. |
| `local_name` | `name` | Updated local display name. |
| `idle`, `closed` | *(none)* | Agent is idle (no active session/connect/export) or shutting down. |
| `radio_blocked` | *(none)* | Radio cleanup could not be confirmed. The agent cannot start another discovery round. |
| `services` | `wifi`, `bluetooth`, `export`, `wifi_active`, `bluetooth_active`, `exporting` | Persisted toggles plus current discovery and conversion activity. |
| `overlay` | `enabled`, `starting`, `message` (`null` or string) | Floating share button state (`enabled: true` only after X11 readiness). |
| `scanning` | `ble_only` | Clear previous rows on a new generation. Without a WLAN binding, the agent discovers peers over Bluetooth and can connect over Wi-Fi Direct. A clean end of a Bluetooth-only scan renews discovery without an intervening error. |
| `candidate` | `row`, `name`, `mark` (short code), `peer` (pinned hint or `null`), `paired`, `incoming`, `enabled`, `direct`, `rssi`, `forget_pending` | `direct` indicates a Wi-Fi Direct offer. Use `enabled` to gate selection. A LAN-only offer stays disabled during a standalone scan. Pending removal allows connection for confirmation only. |
| `candidate_lost` | `row` | Candidate no longer visible in the active scan. |
| `stage` | `operation`, `name` (`"connecting"`, `"verifying"`, `"forgetting"`, `"cleaning_up"`) | Distinguishes a new connection, checking a saved pairing, pending removal and cleanup. |
| `pin` | `operation`, `seconds` | Prompt for 6-digit PIN entry with remaining time. |
| `display_pin` | `operation`, `code`, `seconds` | Display 6-digit PIN without input; clear on cancel, expiry, or exit. |
| `session` | `peer`, `name`, `network`, plus on live connect: `carrier` (`"tcp"` or `"quic"`), `frequency` (MHz or `null`), `peer_uplink_mhz` (MHz or `null`) | Active authenticated session details. |
| `waiting` | `operation`, `name` (string or null) | The name describes the whole batch until approval, then the active file. A reattached view sees the same scope. |
| `sending` | `operation`, `count` | Outbox batch transfer started for `count` files. |
| `draft` | `count`, `revision` | Outbox draft count/revision update. |
| `selection` | `row`, `selected`, `count`, `revision` | Result of `toggle_book`. |
| `file_offer` | `operation`, `transfer`, `name`, `size` | Incoming transfer or batch awaiting `accept` / `reject`. |
| `file_preparing` | `operation`, `name`, `received` (bool) | An active file is being prepared, including after a successful local accept. |
| `file_rejecting` | `operation` | The agent queued a local rejection and is waiting for the transfer to end. |
| `file_batch_waiting` | `operation` | The attach snapshot is replaying an approved batch between files. |
| `file_progress` | `transfer`, `name`, `bytes`, `size` | Byte progress for active send or receive. A full byte count does not indicate a saved file. |
| `file_stage` | `operation`, `transfer`, `name` (string or null), `stage` (`"opening_pipe"`, `"streaming"`, `"verifying"`, or `"awaiting_receipt"`), with `bytes` and `size` during streaming | Current file state, replayed in the attach snapshot. Verification precedes publication on the receiver; awaiting receipt precedes acknowledgment on the sender. |
| `file_saved` | `name`, `more` (bool), `operation` (number when `more` is true, otherwise null) | Incoming file committed to `/mnt/us/documents/Mercury`. The approved batch remains active when `more` is true. |
| `file_sent` | `name` | Outgoing file confirmed saved by recipient. |
| `file_error` | `message` | Active file transfer ended unsuccessfully. |
| `files` | Browse: `name`, `page`, `pages`, `more`, `count`, `revision`; Outbox: `outbox: true`, `page`, `pages`, `more`, `count`, `revision` | Header for 16-row file browser or outbox page. |
| `file_row` | Browse: `row`, `name`, `directory`, `selected`; Outbox: `row`, `name`, `missing` | Row within the current `files` page. |
| `peers` | `page`, `pages`, `more` | Header for 16-row paired devices page. |
| `peer` | `peer`, `name`, `resume`, `auto`, `forget_pending` | Paired device entry. Pending removal disables file transfer and automatic receipt. |
| `forgotten` | `peer` | The agent has processed a confirmed removal. Refresh the current paired page if visible. |
| `recent` | `total`, `free` (document volume bytes), `available` (bool) | Header resetting up to 6 recent transfer rows. |
| `recent_row` | Same fields as `history_row` | Recent transfer summary row. |
| `history` | `page`, `pages`, `more`, plus `inbox: true` for received-files listing | Header for 15-row history or inbox page. |
| `history_row` | `receipt`, `name`, `size`, `time` (Unix seconds), `received`, `result`, plus `peer` (history only) | History or received-file row. |
| `export` | `name`, `pages`, `mode` | Pending share handoff ready for recipient selection (reflowable books report final pages after conversion). |
| `page_preview` | `serial`, `token` | Only the requested serial applies. A 12-character alphanumeric token names a private `preview-<token>` directory with `0.png` through `8.png` under the agent state directory. An empty token means previews are unavailable. |
| `export_target` | `peer`, `name` | Pinned recipient selected for share export (does not start a transfer session yet). |
| `exporting` | `operation`, `name`, optional `connecting: true` | Conversion in progress, or verified PDF waiting for the selected peer (`connecting: true`). |
| `export_warning` | `operation`, `name`, `pages` (1-based damaged source pages for fixed layouts), `unlocated` (count) | Partial conversion warning awaiting `confirm_export`. |
| `export_queued` | `operation` (file exchange), `name` | Checked PDF handed off to the transfer session; final outcome still requires a saved receipt. |
| `export_error` | `message`, `reset` (bool) | Export failed or stopped (`reset: true` clears the share selection). |
| `error` | `message` | Localize the agent’s error code. |

## Security, Detach, and Export Rules

- **No UI filesystem paths:** The UI passes only page-local integer handles; `mercury-agent` opens files relative to its own `/mnt/us/documents` directory descriptor.
- **Window close and standby:** Disconnecting the UI socket stops unpaired discovery and cancels in-progress pairing, while approved transfers and pending export decisions survive. When either standby transport is disabled, idle foreground sessions are released and only enabled trusted standby transports resume; with both disabled, only the local daemon and any enabled share watcher remain active. Reattaching with `hello` receives a fresh snapshot.
- **Share overlay (`mercury-share`):** On UI attach, the agent restores the saved share-button preference (default on for distribution, off for Dev) and spawns `mercury-share --managed` if needed. The child signals readiness only after subscribing to X11 (4-second timeout, independent of discovery). Detaching the UI leaves the watcher running; disabling the toggle, disabling `export`, or shutting down stops it.
- **Export recipient binding:** Selecting a paired peer pins its identity while conversion, validation, SHA-256 hashing, and any warning confirmation run locally without holding a wireless session open. After confirmation, the agent allows up to `30 seconds` to rediscover that exact paired identity. Cancellation, a modified source file, or an identity mismatch aborts release of the PDF.
