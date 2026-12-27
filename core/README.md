# Mercury transfer core

The Windows and Android clients and the Kindle agent use this Rust crate to exchange files over an authenticated [peer-connection](https://github.com/zentialEdwardSu/peer-connection) session. Its Cargo package name is `mercury-core`. All three targets use this implementation of the [file protocol](../protocol/README.md).

## Local storage

Each profile has a private `mercury.sqlite`. The [shared store](src/database.rs) implements `DeviceStore` for device preferences and authenticated removal requests. The clients reuse its connection for drafts, transfer history and settings. Use `SqliteStore::write` for changes that must commit together, then refresh in-memory state. Avoid waiting for a network, SDK or file operation inside a transaction.

The transport SDK retains its own binary identity and pinned-peer records. An authenticated removal confirmation is committed before SDK revocation. A restart retries confirmed revocations. A final transaction deletes the device preferences and confirmed request together.

A send receipt and the corresponding queue change share a transaction. A received-file deletion records intent before touching external storage. After a crash, startup checks presence and updates the receipt without deleting any file. Unavailable locations can be checked on a later launch.

## Integrating a session

1. Pass a connected peer and a `Config` with the local platform, network context and inbox to `Session::start`. The handshake determines whether Kindle document restrictions apply.
2. Submit a file or ordered batch with `Session::command`. The API accepts paths or open handles. Read updates with `Session::next` while the transfer runs.
3. Answer `Update::Offer` or `Update::BatchOffer` with `Command::Accept` or `Command::Reject` and the offer ID. The batch summary includes the aggregate size and the update supplies the validated names in transfer order. An item reported as `Update::Receiving` already has approval from the batch.
4. Use `Saved` or `Published` on the receiver and `Sent` on the sender to mark completion. A progress event only counts bytes. In v3, the receiver pushes a terminal receipt down the reverse half of the file pipe. Keep the receiving session alive for that write. The sending client can shut down as soon as it observes the final `Sent`.

On the sending side, `WaitingForBatch { count, size }` identifies the entire manifest awaiting approval. Display its total size and omit the item index until `BatchApproved`. If the peer rejects the offer, record one refusal for the manifest and retain the queue. A resumed file has independent authorization. Its remaining files may generate another batch decision.

To overlap hashing with dialing, call `PreparingBatch::start(paths, kindle)` from the Tokio runtime. This only reads local files. Keep the queue snapshot with the job. After authentication, check that the selected peer, queue and route policy still match. Submit `Command::Preparing(job, retry)` or drop the job to cancel it. The core rechecks the route, and on resume checks the peer and the complete manifest. Each free reader takes the next file immediately. The limit is two readers on general routes and one on Kindle routes.

Windows and Android use `Session::start_client` and `take_receiver` for separate send and receive actors on one connection. Read both update streams. `Command::Pause(bool)` affects only the observed transfer. `PreparingBatch::named` accepts checked relative tree entries and opens their payloads on demand. Temporary mode disables recovery and requires per-batch user decisions in the host.

Android supplies a `ReceiveDestination` to `Session::start_with_destination` or `Session::start_recoverable`. The core verifies the staged file before calling `prepare`. The adapter copies and verifies the private MediaStore row. Only a successful `PendingPublication::commit` produces `Update::Published` and a saved receipt. Dropping an uncommitted row discards it.

For Windows and Android clients, pass the host’s `Recovery` to `Session::start_client` on each connection. On an outgoing `Command::Batch` interruption, take the token with `Session::take_retry`. After reconnecting to the original peer, submit `Command::Resume` with the unconfirmed paths in order and that token. The client owns reconnect scheduling and cancellation. A failed or unavailable resume leaves the queue intact for review.

## State and I/O

The core uses [statig](https://docs.rs/statig/0.4.1/statig/) for three synchronous, hierarchical machines. The platform owns discovery, pairing and dialing. A [single Tokio task](src/session/driver.rs) owns the connected session and gives each event to the appropriate layer.

| Layer | Decisions |
| --- | --- |
| [Link](src/session/link.rs) | Authenticate before admission, admit one exchange, drain recoverable I/O on link loss and close after cleanup |
| [Batch](src/session/batch_flow.rs) | Prepare local sources, request or grant ordered consent, select one child at a time and reconcile interruptions |
| [File](src/session/file_flow.rs) | Gate staging and pipe admission, stream, submit FIN, verify or wait for a reverse receipt, and resolve cancellation |

The [exchange executor](src/session/exchange.rs) selects an effect from the entered state. The pending future stays pinned when an unrelated event arrives. A cancelled operation cannot deliver its result to a later file. The session continues to process commands, status requests and deadlines while an effect waits. Replies and progress notifications run independently. The [file effects](src/session/transfer.rs) overlap reads and writes and return results to the actor.

When the control connection closes on a recoverable route, [the file state](src/session/file_flow.rs) determines the remaining work. The sender abandons a blocked pipe write immediately. The receiver stops reading, finishes the current disk write and flushes the confirmed prefix. Publication already in progress can finish under its original deadline. The storage commit guard decides whether concurrent cancellation can still prevent publication.

Use `OpeningPipe`, `Streaming`, `Verifying` and `AwaitingReceipt` to display the actual phase. `Streaming.offset` is the confirmed starting position, including zero for a fresh file. A zero-byte file can skip every progress sample. Consumers interested only in offers and outcomes can filter with `Update::is_activity()`.

The bounded update queue reserves space for all required events in a maximum-size manifest. When a host falls behind, the actor drops progress samples first and can decline a new exchange with `busy`. It keeps processing cancellation and receipts for the admitted exchange. A local `Cancel` targets the exchange submitted by the host or observed through `Session::next`. An unread offer for a newer exchange cannot inherit that command.

During publication, the actor answers status queries while the storage adapter runs. A cancellation that arrives after the adapter has claimed the commit waits for its result. For a batch, this withdraws consent for the remaining items even when the current one is saved. On a commit deadline overrun, the host sees `outcome_unknown` and the link closes without a terminal receipt. A late successful commit may supply a recovery receipt if it would leave newer recovery data intact.

[Wire parsing](src/wire.rs), [document checks](src/book.rs) and [inbox storage](src/storage.rs) enforce the rules on incoming data.

## Testing

Run from the repository root with Rust nightly. The [loopback suite](tests/loopback.rs) exercises two local instances over TCP and QUIC. The [document tests](tests/books.rs), loopback tests, Kindle export tests and device check share [Rust fixture generators](../tests/fixtures/src/lib.rs). They create documents in memory or in the test's temporary directory. Edit the [wire message cases](tests/messages.json) directly to preserve exact inputs such as duplicate JSON keys.

```sh
cargo +nightly test --locked -p mercury-core
```

The size boundary test uses large files. Run it separately on a machine with enough free temporary storage.

```sh
cargo +nightly test --locked -p mercury-core --test loopback kindle_size_boundaries -- --ignored
```

The [recovery tests](tests/recovery.rs) exercise TCP and QUIC disconnects, changed files and cached receipts. To test a connected but stalled sender, allow just over one minute.

```sh
cargo +nightly test --locked -p mercury-core --test recovery stalled_pipe -- --ignored
```

### Physical device checks

Build the [device check](examples/mercury_check.rs) for each endpoint with `cargo +nightly build --locked --release -p mercury-core --example mercury_check` and its usual target toolchain. Start `mercury_check host PORT NEW_DIRECTORY` first, then run `mercury_check client PORT NEW_DIRECTORY` on the other endpoint. Supply the host's one-time code on the client's standard input. Use a new private directory on each device and keep the code out of logs. The default route uses loopback.

For a LAN run, set `MERCURY_CHECK_LAN` to the host's private IPv4 address on **both** devices. Set `MERCURY_CHECK_TRANSPORT` to the same value on each side.

| Value | Client | Host | File transport |
| --- | --- | --- | --- |
| `tcp` | Android | Windows | TCP |
| `quic` | Android | Windows | QUIC |
| `kindle-windows` | Kindle | Windows | TCP |
| `kindle-android` | Kindle | Android | TCP |

Each run verifies pairing, reconnection, bidirectional file hashes, save receipts, rejection and cancellation. The independent test control connection uses TCP. Setting `LARGE_MIB=150` on both sides adds a 150 MiB synthetic PDF. On Android–Windows routes, the receiver also closes the data connection after progress begins. The check verifies that the reconnect resumes at the retained offset and preserves the original same-name file. Remove the dedicated directories after the run to discard test identities and samples.
