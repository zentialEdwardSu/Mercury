# Mercury File Protocol v2

Mercury v2 runs over an authenticated [peer-connection V5 session](https://github.com/zentialEdwardSu/peer-connection/blob/ae091e16913c55fb1233d4cbdd0869b5f480b8f7/docs/protocol-v5.md) returned by a live handoff. Discovery metadata is provisional; transfer authorization derives solely from the authenticated peer identity, the `mercury.hello` handshake, and recipient approval or per-peer auto-receive permission.

## Control Messages

Every V5 call, reply, and notification carries a single flat UTF-8 JSON object of at most `32,768` encoded bytes. Parsers reject UTF-8 BOMs, invalid UTF-8, duplicate or unknown keys, trailing tokens, arrays, nested objects, floating-point or negative numbers, and wrong scalar types. Sizes and counters are unsigned integers (`0` to `2^63 - 1`).

All requests include `"v": 2` and `"op"`. Every operation except `mercury.hello` and `idle` also carries `"id"`, a random 16-byte transfer identifier encoded as 32 lowercase hex characters. Keep the same `id` throughout a transfer's lifecycle. Application IDs are independent of SDK request IDs. Protocol v1 (`demo.hello`) and legacy `text.send` are rejected.

| V5 Primitive | `op` | Additional Request Fields | Behavior |
| --- | --- | --- | --- |
| Call | `mercury.hello` | `platform` (`"android"`, `"windows"`, `"kindle"`), `network` (`"auto"`, `"lan"`, `"p2p"`), optional `seen` (8 lowercase hex chars) | Automatic sessions (`"auto"`) omit `seen`; both peers exchange concurrent `mercury.hello` calls and replies, and both platform claims must agree. Explicit diagnostic sessions (`"lan"` or `"p2p"`) use a one-way initiator call carrying the 4-byte peripheral nonce in `seen`. Mixing modes fails. |
| Call | `batch.offer` | `id`, `manifest` (UTF-8 JSON string encoding a non-empty array of `{id, name, kind, size, sha256}`) | Requests a single recipient decision for an ordered multi-file sequence. The outer message stays flat and within `32,768` bytes. |
| Call | `file.offer` | `id`, `name`, `kind`, `size`, `sha256` (64 lowercase hex chars) | Proposes a single file matching the negotiated route policy. Receiver validates metadata and free space, obtains approval (or consumes a matching batch grant), and opens exclusive staging before replying `ok: true`. |
| Notify | `file.progress` | `id`, `bytes` | Advisory, coalescible cumulative byte count reported by the receiver (`0 <= bytes <= size`, monotone). |
| Call | `file.status` | `id` | Queries current or cached terminal state for `id`. |
| Call | `file.cancel` | `id` | Cancels an active offer or transfer from either side. If publication has already completed, `saved` wins the race and the file remains published. |
| Notify | `idle` | *(none)* | Keepalive sent every 10 seconds (both peers in `"auto"` mode; initiator in explicit mode). Does not reset the user-activity idle timer. |

### Replies and Errors

Every call reply includes `"v": 2`, boolean `"ok"`, and `"id"` when the request carried a valid 32-hex `id`.

- **Failure reply:** `{"v":2,"ok":false,"error":"<code>"}` (plus `"id"` when applicable).
- **`mercury.hello` success:** `{"v":2,"ok":true,"platform":"...","network":"..."}`.
- **`batch.offer` / `file.offer` success:** `{"v":2,"ok":true,"id":"..."}`.
- **`file.status` / `file.cancel` success:** `{"v":2,"ok":true,"id":"...","state":"..."}` where `state` is one of:
  - `receiving` or `verifying`
  - `saved` (also includes `size` and `sha256`)
  - `cancelled`
  - `failed` (also includes `error`)

Note that a successful `file.status` RPC (`ok: true`) can report `"state": "failed"` with an error code. The complete 16-code error vocabulary defined in [core/src/wire.rs](../core/src/wire.rs) is:

`bad_request`, `version`, `mismatch`, `busy`, `rejected`, `expired`, `unsafe_name`, `unsupported_file_type`, `too_large`, `no_space`, `io`, `hash`, `length`, `cancelled`, `unknown_id`, `conflict`.

Three malformed control frames or notifications terminate the session.

## Batch Offers

Single-file transfers send `file.offer` directly. For multiple files, the sender validates and opens all file handles first, then sends `batch.offer` with a fresh batch `id` and a `manifest` JSON string listing `{id, name, kind, size, sha256}` objects in transfer order. Every item `id` must be unique within the manifest, distinct from the batch `id`, and unused in the session ledger.

The receiver validates every entry against the route file policy and checks aggregate storage space before prompting once for the batch. Rejecting `batch.offer` releases the slot without transferring file bytes.

Approval creates a single-use, session-scoped grant for that exact sequence. Each subsequent `file.offer` must match all five fields of the next expected entry. Any mismatch, transfer error, cancellation, disconnect, or inter-item timeout (`90 s` in Rust `demo-core`; `30 s` in Android `DemoSession.kt`) invalidates the remaining grant. Each file still completes with its own `saved` receipt; senders remove only confirmed items from their persistent outbox so already-saved files survive interruption.

## Route File Policy

- **Kindle route** (either peer has `platform: "kindle"`): `kind` must be the canonical lowercase extension (`pdf`, `txt`, `mobi`, `prc`, `azw`, `azw1`, `azw3`, `azw4`, `azw8`, `kfx`, `tpz`, `pobi`, `kdf`, or `yj`), size must be `1` to `1,073,741,824` bytes (`1 GiB`), and container validation runs before publication. EPUB is not allowed on Kindle routes. See [book-v1/README.md](book-v1/README.md) and [core/src/book.rs](../core/src/book.rs).
- **General route** (Windows and Android): `kind` is always `"file"`, and size may be `0` to `2^63 - 1` bytes subject to available storage.
- **Basename and integrity:** Both endpoints validate the filename on raw, NFC, and NFKC forms, verify byte length and SHA-256 independently, and publish without overwriting existing files.

## Transfer Lifecycle and Timeouts

1. **Single slot and ledger:** A session holds one active transfer slot across both directions from preparation or offer through verification. The session ledger retains up to `128` completed/rejected IDs for `10 minutes` (`600 s`) to handle protocol retries; reusing an active ID returns `busy` (same offer) or `conflict` (different offer), and reusing a finished or rejected ID returns `conflict`. This session ledger is separate from permanent local transfer history.
2. **Data pipe:** After `file.offer` succeeds, the sender opens one V5 pipe named `mercury.file.v2/<id>`. Only the matching receiver accepts it; unexpected pipes are rejected with `unknown_id`. Raw file bytes stream without framing or compression in buffers of at most `65,536` bytes while both sides re-hash and check byte count.
3. **Commit and reverse EOF:** The sender closes its write half (`finish`). The receiver requires exact EOF, verifies length, container rules (on Kindle routes), and SHA-256, commits the file to the local inbox without clobbering, records the terminal ledger entry, and closes the reverse direction without sending payload bytes.
4. **Completion receipt:** The sender reports success only after observing empty reverse EOF and receiving a `file.status` reply with `state: "saved"` matching `size` and `sha256`. Progress updates and write-half EOF alone do not confirm delivery. If teardown fails, inspect the receiver inbox before retrying.

### Operational Limits

- Handshake (`mercury.hello`): `5 s` (Rust) / `8 s` (Android)
- User approval decision: `60 s` (sender offer/batch RPC timeout: `70 s`)
- Data pipe open / accept: `15 s`
- Per-I/O read, write, or finish step: `30 s` (no fixed 15-minute total transfer cap)
- Reverse-EOF verification wait: `30 + min(size / 2 MiB, 3600)` seconds in Rust `demo-core` (`30 s` in Android `SessionFiles.kt`)
- Post-EOF `file.status` polling budget: `30 s` (`1 s` interval)
- Keepalive (`idle`): every `10 s`
- Idle session expiry (Rust): `300 s` normally, `120 s` when the uplink was disrupted; undisturbed Kindle routes stay open after the UI closes. Always close the session and release the handoff so the platform can restore its network.

## Vectors and Verification

Run `python protocol/generate.py` from the repository root to regenerate [messages.json](messages.json) and the [book-v1](book-v1/README.md) fixture corpus consumed by both Rust and Kotlin tests.

The TCP and QUIC loopback suite in [core/tests/loopback.rs](../core/tests/loopback.rs) starts two real runtime instances to verify acceptance, rejection, cancellation, duplicate IDs, filename collisions, malformed frames, and 1 GiB Kindle boundaries.
