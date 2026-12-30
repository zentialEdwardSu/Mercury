# Mercury File Protocol v3

Mercury v3 runs over an authenticated [peer-connection V5 session](https://github.com/zentialEdwardSu/peer-connection/blob/main/docs/protocol-v5.md) returned by a live handoff. Discovery metadata is provisional; transfer authorization derives solely from the authenticated peer identity, the `mercury.hello` handshake, and recipient approval or per-peer auto-receive permission.

## Control Messages

Every V5 call, reply, and notification carries a single flat UTF-8 JSON object of at most `32,768` encoded bytes. Parsers reject UTF-8 BOMs, invalid UTF-8, duplicate or unknown keys, trailing tokens, arrays, nested objects, floating-point or negative numbers, and wrong scalar types. Sizes and counters are unsigned integers (`0` to `2^63 - 1`).

All requests include `"v": 3` and `"op"`. Every operation except `mercury.hello`, `mercury.invite` and `idle` also carries `"id"`, a random 16-byte transfer identifier encoded as 32 lowercase hex characters. Keep the same `id` throughout a transfer's lifecycle. Application IDs are independent of SDK request IDs. Both endpoints must speak v3. A version mismatch ends the handshake without a downgrade.

| V5 Primitive | `op` | Additional Request Fields | Behavior |
| --- | --- | --- | --- |
| Call | `mercury.hello` | `platform` (`"android"`, `"windows"`, `"kindle"`), `network` (`"auto"`, `"lan"`, `"p2p"`), optional `seen` (8 lowercase hex chars) | Automatic sessions (`"auto"`) omit `seen`; both peers exchange concurrent `mercury.hello` calls and replies, and both platform claims must agree. Explicit diagnostic sessions (`"lan"` or `"p2p"`) use a one-way initiator call carrying the 4-byte peripheral nonce in `seen`. Mixing modes fails. |
| Call | `mercury.forget` | `id`, `platform`, `network` (`"auto"`) | Replaces the opening hello when the authenticated peer has a pending removal. The receiver saves the request before returning a hello reply with the same `id`. |
| Call | `mercury.forget.commit` | `id` | Both endpoints confirm the same removal after verifying both opening calls and their replies. The success reply echoes `id`. |
| Call | `mercury.invite` | `platform`, `network` (`auto`) | Request a temporary Windows or Android session during the reciprocal hello. |
| Call | `batch.part` | `id`, `offset`, `part` | Append a UTF-8 manifest segment at the exact byte offset before the final offer. |
| Notify | `file.pause` | `id`, `sender`, `paused` | Change the issuing side’s pause flag for one active file. The stream can advance once both sides clear their flags. |
| Call | `file.withdraw` | `id` | Receiver-initiated cancellation routed to the outbound actor. |
| Call | `batch.offer` | `id`, `manifest` (UTF-8 JSON string encoding a non-empty array of `{id, name, kind, size, sha256}`) | Requests a single recipient decision for an ordered multi-file sequence. The outer message stays flat and within `32,768` bytes. |
| Call | `file.offer` | `id`, `name`, `kind`, `size`, `sha256` (64 lowercase hex chars) | Proposes a single file matching the negotiated route policy. Receiver validates metadata and free space, obtains approval (or consumes a matching batch grant), and opens exclusive staging before replying `ok: true`. |
| Call | `file.resume` | Identical to the original `file.offer` | Paired Windows and Android sessions over LAN or Wi-Fi Direct. Requests the retained prefix or saved receipt for one interrupted file on a new authenticated session. |
| Notify | `file.progress` | `id`, `bytes` | Advisory cumulative byte count (`0 <= bytes <= size`, monotone). One send can be in flight while the latest sample replaces any pending sample. Late progress is ignored. |
| Call | `file.status` | `id` | Diagnostic snapshot of current or cached state. Transfer completion requires no status call. |
| Call | `file.cancel` | `id` | Cancels the named incoming offer or transfer. If publication has already completed, `saved` wins the race and the file remains published. |
| Notify | `idle` | *(none)* | Keepalive sent every 10 seconds (both peers in `"auto"` mode; initiator in explicit mode). Does not reset the user-activity idle timer. |

After a new permanent pairing between Windows or Android devices, the initial connection closes without a file transfer. Each side sends an `idle` notification after validating both hello messages and waits up to one second for the peer before closing. This lets queued replies reach the peer. The notification grants no permissions. Kindle, temporary sessions and resumed connections remain available for transfers.

### Temporary sessions

An unpaired invitation uses a fresh in-memory SDK identity and the responder’s explicit consent. An already paired peer can request temporary mode during the authenticated hello. The invitation response has the hello response shape. The receiver can decline. Device names are discovery hints. The one-click first encounter does not independently verify the nearby person’s identity. No code is entered or compared.

After acceptance, each batch requires manual approval in either direction, including when a stored device preference allows automatic delivery. A refusal or a decision timeout releases that batch. The host keeps the session open in the background and closes it on exit or loss of the authenticated connection. Temporary sessions have no recovery cache, no new durable pin and no reconnect authorization. Delivery history remains local.

### Removing a pairing

Only the identity authenticated by the SDK is eligible. Discovery hints never authorize removal. Pending removals survive restarts and block file offers. Each session uses a fresh request ID. If both peers request removal, both use the lexicographically smaller ID for the reciprocal commit calls. Both must receive the matching commit and a successful reply to their own commit before recording local confirmation. An idle notification allows queued replies to drain before closing. The host replays confirmed local cleanup before the next discovery round, including after a restart.

An unsupported request, failure before confirmation or mismatched ID leaves the request pending. Normal sessions retain the original hello format. This exchange requires an existing authenticated pairing on both endpoints.

### Replies and Errors

Every call reply includes `"v": 3`, boolean `"ok"`, and `"id"` when the request carried a valid 32-hex `id`.

- **Failure reply:** `{"v":3,"ok":false,"error":"<code>"}` (plus `"id"` when applicable).
- **`mercury.hello` success:** `{"v":3,"ok":true,"platform":"...","network":"..."}`.
- **`batch.offer` / `file.offer` success:** `{"v":3,"ok":true,"id":"..."}`.
- **`file.resume` success:** `{"v":3,"ok":true,"id":"...","state":"ready","offset":123,"prefix":"..."}` or a `saved` reply as defined below.
- **`file.status` / `file.cancel` success:** `{"v":3,"ok":true,"id":"...","state":"..."}` where `state` is one of:
  - `receiving` or `verifying`
  - `saved` (also includes `size` and `sha256`)
  - `cancelled`
  - `failed` (also includes `error`)

Note that a successful `file.status` RPC (`ok: true`) can report `"state": "failed"` with an error code. The complete 16-code error vocabulary defined in [core/src/wire.rs](../core/src/wire.rs) is:

`bad_request`, `version`, `mismatch`, `busy`, `rejected`, `expired`, `unsafe_name`, `unsupported_file_type`, `too_large`, `no_space`, `io`, `hash`, `length`, `cancelled`, `unknown_id`, `conflict`.

Three malformed control frames or notifications terminate the session.

## Batch Offers

Single-file transfers send `file.offer` directly. For multiple files, the sender validates the sources first, then sends `batch.offer` with a fresh batch `id` and a `manifest` JSON string listing `{id, name, kind, size, sha256}` objects in transfer order. Every item `id` must be unique within the manifest, distinct from the batch `id`, and unused in the session ledger.

For a large manifest, the sender splits the JSON string at UTF-8 boundaries. Sequential `batch.part` calls start at byte offset zero, followed by `batch.offer` carrying the remaining text under the same random batch ID. Each part requires an acknowledgement with that ID. Assembly permits one sequence per direction for up to 120 seconds, 8 MiB and 10,000 items. Parts grant no transfer or filesystem access. Kindle continues to use a single control message.

The receiver validates every entry against the route file policy before prompting once for the batch. After approval it checks aggregate storage space before granting the batch. Rejecting `batch.offer` releases the slot without transferring file bytes.

Approval creates a single-use, session-scoped grant for that exact sequence. Each subsequent `file.offer` must match all five fields of the next expected entry. Any mismatch, transfer error, cancellation, disconnect, or inter-item timeout (`90 s`) invalidates the remaining grant. Each file still completes with its own `saved` receipt. Senders remove only confirmed items from their persistent outbox so already-saved files survive interruption.

Between files, `file.cancel` may name the batch or the next authorized item. The receiver revokes the grant and records cancellation for both IDs so retries receive the same result. A previously saved file retains its own receipt. When cancellation races an in-progress publication, the receiver waits for the actual outcome of that file and revokes the remaining grant. A saved item can therefore be followed by a cancelled batch.

## Route File Policy

- **Kindle routes** require the canonical lowercase extension as `kind` (`pdf`, `txt`, `mobi`, `prc`, `azw`, `azw1`, `azw3`, `azw4`, `azw8`, `kfx`, `tpz`, `pobi`, `kdf`, or `yj`) and a size of `1` to `1,073,741,824` bytes (`1 GiB`). Both endpoints enforce the [Kindle document policy](kindle-documents.md) before publication. See [core/src/book.rs](../core/src/book.rs).
- **General route** (Windows and Android): ordinary files use `kind="file"`, and size may be `0` to `2^63 - 1` bytes subject to available storage.
- **Folders on Windows and Android.** A `tree:` kind followed by a 32-digit random lowercase hex ID groups one top-level directory. The name is its relative NFC path with `/` separators. An empty directory has a trailing slash and an empty, hashed payload. Validate all components before accepting a path. Limit each component to 180 UTF-8 bytes, the path to 2,048 bytes and the depth to 32. The receiver allocates a new local root on collision and reuses it for accepted items. Windows rejects reparse points. Android publishes under a user-authorized tree. File IDs, grants, digest checks and receipts apply as for individual files.
- **Basename and integrity:** Both endpoints validate the filename on raw, NFC, and NFKC forms, verify byte length and SHA-256 independently, and publish without overwriting existing files.

## Transfer Lifecycle and Timeouts

1. **Directional slots and ledger.** Windows and Android handle one outgoing and one incoming batch concurrently on each authenticated link. Each direction owns its activity, decisions and ledger. The Kindle document flow retains one slot. The session ledger retains up to `128` completed/rejected IDs for `10 minutes` (`600 s`) to handle protocol retries; reusing an active ID returns `busy` (same offer) or `conflict` (different offer), and reusing a finished or rejected ID returns `conflict`. This session ledger is separate from permanent local transfer history.
2. **Data pipe:** After `file.offer` succeeds, the sender opens one V5 pipe named `mercury.file.v3/<id>`. Only the matching receiver accepts it; unexpected pipes are rejected with `unknown_id`. Raw file bytes stream without framing or compression in buffers of at most `65,536` bytes while both sides re-hash and check byte count.
3. **Commit.** The sender closes its write half with `finish`. The receiver requires exact EOF, verifies length, container rules on Kindle routes and SHA-256, then publishes without overwriting existing files. It records the terminal result before sending the receipt. Cancellation that wins before publication prevents a later commit.
4. **Reverse receipt.** The receiver writes one flat UTF-8 JSON object of at most 512 bytes to the reverse half of the same pipe and calls `finish`. The object has the same fields as a successful status reply with state `saved`, `failed` or `cancelled`. A sender reads through reverse EOF, allowing fragmentation. It confirms delivery only for `saved` with matching `id`, `size` and `sha256`. Empty EOF, multiple objects, pending states and invalid fields fail the transfer. A lost connection before the receipt leaves the item unconfirmed.

### State transitions

The [session, batch and file machines](../core/README.md#state-and-io) process one event at a time per direction. An accepted batch reserves that direction between items. An offer that differs from the next authorized item invalidates the remaining grant. A completed child advances its parent in the same event loop turn.

| Layer | Normal path | Other exits |
| --- | --- | --- |
| Session | Authenticating → Ready → Exchanging → Ready | On a recoverable disconnect, finish the accepted write or commit before closing. Explicit stop and the third protocol violation initiate shutdown. |
| Outgoing batch | Preparing → Offering → Sending → Completed | A single file skips the manifest. Resume reconciles one item before requesting fresh approval for the remaining suffix. |
| Incoming batch | AwaitingApproval → CheckingSpace → Approved → Receiving | Return to Approved for the next item or complete on the last save. A mismatched or expired grant cannot authorize later files. |
| Outgoing file | Offering → OpeningPipe → Sending → Finishing → AwaitingReceipt → Completed | Only a matching saved resume result can skip the data pipe. On eligible interruptions, retain the unconfirmed suffix. |
| Incoming file | AwaitingApproval → Staging → WaitingForPipe → AcceptingPipe → Receiving → Verifying → Completed | A matching grant skips the prompt. Cancellation before commit prevents publication. A prior commit remains saved. |

Progress measures bytes only. The UI receives explicit state changes and a separate final result. Neither a full progress bar nor one saved file in a batch proves that the batch succeeded.

Before the sender starts `finish`, an interrupted fresh stream cannot produce a saved file. Losing a cancellation reply at that point leaves the transfer incomplete. Once `finish` starts, FIN may reach the receiver even when the local write reports an error. A missing receipt and inconclusive cancellation then leave delivery unconfirmed. A lost response to a resume request can also conceal an earlier save.

If publication has started and exceeds its deadline, the receiver closes the link and reports `outcome_unknown` locally. An operating system call already in progress may still succeed. The user should check the destination before manually resending an unconfirmed item. These local outcomes do not add wire error codes.

### Recovery on paired Windows and Android sessions

Ordinary offers, data framing and whole-file SHA-256 stay unchanged. An interrupted sender reconnects to the same authenticated peer, checks the remaining source files against the original manifest and sends `file.resume` for the first unconfirmed item. A receiver with recovery enabled keeps separate in-memory entries for up to 256 partial files and saved receipts for 300 seconds. After direct-link loss the host releases the wireless lease and waits for manual retry. Waiting for another route keeps the original deadline. A new Wi-Fi switch requires consent. Either process exiting invalidates the retry. The peer identity, transfer ID, offer fields, inbox and destination type must match. Normal offers cannot claim a partial file.

- For a partial file the receiver checks approval again and returns the number of contiguous staged bytes (`0 <= offset <= size`) and their SHA-256 (`prefix`, 64 lowercase hex digits). The sender opens the pipe and verifies the source prefix concurrently. It sends bytes starting at `offset` only after both operations succeed. Both parties continue hashing in order. The receiver verifies the entire staged file before publishing it.
- If the file was already published, a matching `saved` receipt completes the item immediately without opening another pipe. Any remaining files need a fresh offer and approval. The previous batch grant expired with the lost connection.
- Missing or expired entries return `unknown_id`. Stop automatic recovery. A fresh offer could duplicate an already published file.

### Operational Limits

- Handshake (`mercury.hello`): `5 s`
- Local preparation after session submission has a `300 s` budget, reduced to `120 s` on a disrupted uplink. Windows and Android can start local hashing while dialing.
- User approval allows `60 s`. The receiver allows `65 s` total for the decision and storage preparation. The sender allows `70 s` for the offer RPC.
- Data pipe opening allows `15 s`. Waiting for and accepting the incoming pipe share one `15 s` deadline.
- Data read, write or sender finish step: `60 s`. An explicit pause suspends payload I/O and its timeout while control frames, heartbeats and cancellation continue. Disk I/O steps in the stream loop: `30 s`. No total file transfer deadline.
- First read after resuming: `max(60, 30 + min(offset / 2 MiB, 3600))` seconds to allow the sender to verify the retained prefix
- Local prefix verification and final publication each allow `30 + min(bytes / 2 MiB, 3600)` seconds for their respective byte counts. The receiver allows `5 s` to write the receipt and FIN. The sender uses a single deadline of the file verification budget plus `5 s` across all receipt fragments and reverse EOF.
- Windows and Android release ordinary idle links after a six-second receipt drain. Each active direction prevents idle shutdown. A temporary session remains open between batches.
- LAN reconnect backoff after data interruption: `1 s`, `2 s`, `4 s` per unconfirmed file. Each attempt allows `8 s` for rediscovery and uses a `15 s` SDK connection timeout.
- Keepalive (`idle`): every `10 s`
- On Windows and Android duplex routes, three keepalive intervals (`30 s`) without an inbound control event or received data progress trigger the link-loss transition. Outbound writes cannot demonstrate peer liveness. Keepalives do not extend the per-operation data timeout. Explicit routes and Kindle sessions retain their own I/O deadlines.
- Single-slot session expiry (Rust): `300 s` normally, `120 s` when the uplink was disrupted; undisturbed Kindle routes stay open after the UI closes. Always close the session and release the handoff so the platform can restore its network.

## Vectors and Verification

Run `cargo +nightly test --locked -p mercury-core` from the repository root to check the [wire messages](../core/tests/messages.json) and [document policy](../core/tests/books.rs). The [Rust test helpers](../tests/fixtures/src/lib.rs) generate sample documents on demand.

The TCP and QUIC loopback suite in [core/tests/loopback.rs](../core/tests/loopback.rs) starts two real runtime instances to verify acceptance, rejection, cancellation, duplicate IDs, filename collisions, malformed frames, and 1 GiB Kindle boundaries.
