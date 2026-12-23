# Mercury transfer core

The Windows and Android clients and the Kindle agent use this Rust crate to exchange files over an authenticated [peer-connection](https://github.com/zentialEdwardSu/peer-connection) session. Its Cargo package name is `demo-core`. All three targets use this implementation of the [file protocol](../protocol/README.md).

## Integrating a session

1. Pass a connected peer and a `Config` with the local platform, network context and inbox to `Session::start`. The handshake determines whether Kindle document restrictions apply.
2. Submit a file or ordered batch with `Session::command`. The API accepts paths or open handles. Read updates with `Session::next` while the transfer runs.
3. Answer `Update::Offer` or `Update::BatchOffer` with `Command::Accept` or `Command::Reject` and the offer ID. The batch summary includes the aggregate size and the update supplies the validated names in transfer order. An item reported as `Update::Receiving` already has approval from the batch.
4. Use `Saved` or `Published` on the receiver and `Sent` on the sender to mark completion. A progress event only counts bytes. Call `Session::shutdown` when leaving the session.

Android calls `Session::start_with_destination` with a `ReceiveDestination`. The core verifies the staged file before calling `prepare`. The adapter copies and verifies the private MediaStore row. Only a successful `PendingPublication::commit` produces `Update::Published` and a saved receipt. Dropping an uncommitted row discards it.

The [session loop](src/session.rs) coordinates requests. [Wire parsing](src/wire.rs), [document checks](src/book.rs) and [inbox storage](src/storage.rs) enforce the rules on incoming data.

## Testing

Run from the repository root with Rust nightly. The [loopback suite](tests/loopback.rs) exercises two local instances over TCP and QUIC.

```sh
cargo +nightly test --locked -p demo-core
```

The size boundary test uses large files. Run it separately on a machine with enough free temporary storage.

```sh
cargo +nightly test --locked -p demo-core --test loopback kindle_size_boundaries -- --ignored
```
