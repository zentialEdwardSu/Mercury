//! File effects. Each operation returns its result to the session actor. No
//! operation changes protocol state or starts the following phase.
use super::*;
use peer_runtime::Pipe;
use recovery::Partial;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) struct Source {
    pipe: Pipe,
    file: tokio::fs::File,
    digest: Sha256,
    pub offset: u64,
}

impl App {
    pub(super) async fn offer(&self, o: &Offer, resume: bool) -> Result<Option<Value>> {
        let mut v = serde_json::to_value(o).unwrap();
        v["v"] = 3.into();
        v["op"] = if resume { "file.resume" } else { "file.offer" }.into();
        let accepted = match rpc(&self.peer, v, 70).await {
            Ok(v) => v,
            Err("unknown_id") if resume => return Err("resume_unavailable"),
            Err(e) => return Err(e),
        };
        if resume && accepted["state"] == "saved" {
            return if saved(&accepted, o) {
                Ok(None)
            } else {
                Err("mismatch")
            };
        }
        Ok(Some(accepted))
    }

    pub(super) async fn open_source(
        &self,
        file: File,
        id: &str,
        resume: bool,
        accepted: Value,
    ) -> Result<Source> {
        // Dropping the pending effect also stops a blocking prefix reader.
        let (_lifetime, stop) = watch::channel(());
        let offset = accepted["offset"].as_u64().unwrap_or(0);
        let name = format!("{PIPE}{id}");
        let opening = self.network(15, self.peer.open_pipe(&name));
        // Rebuild the standard SHA-256 state locally. Never trust a peer's offset
        // without checking that the source prefix matches the retained bytes.
        let source = async {
            if !resume {
                return Ok((tokio::fs::File::from_std(file), Sha256::new()));
            }
            let prefix = accepted["prefix"].as_str().ok_or("mismatch")?.to_owned();
            step(
                verification_timeout(offset),
                tokio::task::spawn_blocking(move || {
                    use std::io::Read;
                    let mut file = file;
                    let mut hash = Sha256::new();
                    let mut buf = vec![0; book::CHUNK];
                    let mut left = offset;
                    while left != 0 {
                        if stop.has_changed().is_err() {
                            return Err("cancelled");
                        }
                        let n = left.min(buf.len() as u64) as usize;
                        file.read_exact(&mut buf[..n]).map_err(|_| "io")?;
                        hash.update(&buf[..n]);
                        left -= n as u64;
                    }
                    if hex::encode(hash.clone().finalize()) != prefix {
                        return Err("mismatch");
                    }
                    Ok((tokio::fs::File::from_std(file), hash))
                }),
            )
            .await?
        };
        // Pipe admission and local prefix validation are independent. Sending
        // any payload requires both to have succeeded.
        let (pipe, (file, digest)) = tokio::try_join!(opening, source)?;
        Ok(Source {
            pipe,
            file,
            digest,
            offset,
        })
    }

    pub(super) async fn send_data(&self, o: &Offer, source: Source) -> Result<Pipe> {
        let Source {
            mut pipe,
            mut file,
            mut digest,
            offset,
        } = source;
        let mut n = offset;
        let mut progress = None;
        let mut buf = vec![0; book::CHUNK];
        let mut next = vec![0; book::CHUNK];
        let mut bytes = step(30, file.read(&mut buf)).await?;
        while bytes != 0 {
            n += bytes as u64;
            if n > o.size {
                return Err("length");
            }
            digest.update(&buf[..bytes]);
            // Tokio's filesystem pool reads ahead while the current block is
            // in flight. Two fixed buffers bound memory and preserve byte order.
            let (_, read) = tokio::try_join!(
                self.payload(DATA_IDLE, pipe.write_all(&buf[..bytes])),
                step(30, file.read(&mut next)),
            )?;
            std::mem::swap(&mut buf, &mut next);
            bytes = read;
            if n == o.size
                || progress.is_none_or(|p: Instant| p.elapsed() >= Duration::from_millis(200))
            {
                progress = Some(Instant::now());
                self.progress(Update::Progress {
                    id: o.id.clone(),
                    bytes: n,
                    size: o.size,
                });
            }
        }
        if n != o.size {
            return Err("length");
        }
        if hex::encode(digest.finalize()) != o.sha256 {
            return Err("hash");
        }
        Ok(pipe)
    }

    pub(super) async fn finish_data(&self, mut pipe: Pipe) -> Result<Pipe> {
        self.network(DATA_IDLE, pipe.finish()).await?;
        Ok(pipe)
    }

    pub(super) async fn receipt(&self, o: &Offer, mut pipe: Pipe) -> Result<()> {
        // One deadline covers verification, a possibly fragmented receipt and
        // reverse FIN. A peer cannot extend it by trickling individual bytes.
        let mut receipt = [0u8; wire::MAX_RECEIPT + 1];
        let used = self
            .network(verification_timeout(o.size) + RECEIPT_IO, async {
                let mut used = 0;
                while used < receipt.len() {
                    let n = pipe.read_into(&mut receipt[used..]).await?;
                    if n == 0 {
                        break;
                    }
                    used += n;
                }
                Ok::<_, peer_runtime::Error>(used)
            })
            .await?;
        wire::receipt(&receipt[..used], o)
    }

    // Never drop a partially completed write or reread a block on pause.
    // The heartbeat and actor cancellation continue while both IO budgets sleep.
    async fn payload<T, E>(
        &self,
        limit: u32,
        io: impl Future<Output = std::result::Result<T, E>>,
    ) -> Result<T> {
        active_io(
            Some(&self.peer),
            self.paused.subscribe(),
            limit * SECOND,
            io,
        )
        .await
        .map_err(|e| self.network_error(e))
    }

    fn network_error(&self, reason: &'static str) -> &'static str {
        if self.recovery.is_some() {
            "interrupted"
        } else {
            reason
        }
    }

    pub(super) async fn network<T, E>(
        &self,
        limit: u32,
        f: impl Future<Output = std::result::Result<T, E>>,
    ) -> Result<T> {
        self.peer
            .with_default_timeout(limit * SECOND, f)
            .await
            .map_err(|_| "expired")
            .and_then(|res| res.map_err(|_| "io"))
            .map_err(|e| self.network_error(e))
    }

    pub(super) async fn stage(
        &self,
        offer: Offer,
        retained: Option<Partial>,
        until: Instant,
    ) -> Result<(Partial, File)> {
        let c = self.c.clone();
        let destination = self.destination.clone();
        prepare_until(until, move || {
            let part = match retained {
                Some(part) => {
                    storage::check_remaining(&c, offer.size, part.bytes, destination.as_deref())?;
                    if part.file.as_file().metadata().map_err(|_| "io")?.len() != part.bytes {
                        return Err("length");
                    }
                    part
                }
                None => Partial {
                    file: storage::stage(&c, &offer, destination.as_deref())?,
                    bytes: 0,
                    digest: Sha256::new(),
                },
            };
            let handle = part.file.as_file().try_clone().map_err(|_| "io")?;
            Ok::<_, &'static str>((part, handle))
        })
        .await
    }

    pub(super) async fn receive_data(
        &self,
        o: &Offer,
        stream: &mut Pipe,
        file: File,
        part: &mut Partial,
        mut disconnected: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<()> {
        let resume = part.bytes > 0;
        let mut file = tokio::fs::File::from_std(file);
        let mut buf = vec![0; book::CHUNK];
        let mut next = vec![0; book::CHUNK];
        let mut prefix = Vec::new();
        let mut progress = None;
        let first = if resume {
            DATA_IDLE.max(verification_timeout(part.bytes))
        } else {
            DATA_IDLE
        };
        // Race link loss against reads only. The current disk write must
        // finish and update the digest before its prefix can be retained.
        let mut read = tokio::select! {
            biased;
            _ = &mut disconnected => Err("interrupted"),
            read = self.payload(first, stream.read_into(&mut buf)) => read,
        };
        loop {
            let bytes = match read {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    // Includes only bytes handed to the file writer, never read-ahead.
                    step(30, file.flush()).await?;
                    if self.recovery.is_some() {
                        step(30, file.sync_data()).await?;
                    }
                    return Err(e);
                }
            };
            if part.bytes + bytes as u64 > o.size {
                return Err("length");
            }
            if prefix.len() < 78 && self.c.kindle_route() {
                prefix.extend_from_slice(&buf[..bytes.min(78 - prefix.len())]);
                if prefix.len() == 78 {
                    book::header(&o.kind, &prefix)?;
                }
            }
            let write = async {
                step(30, file.write_all(&buf[..bytes])).await?;
                part.digest.update(&buf[..bytes]);
                part.bytes += bytes as u64;
                let n = part.bytes;
                if n == o.size
                    || progress.is_none_or(|p: Instant| p.elapsed() >= Duration::from_millis(250))
                {
                    progress = Some(Instant::now());
                    self.progress(Update::Progress {
                        id: o.id.clone(),
                        bytes: n,
                        size: o.size,
                    });
                    self.progress_tx.send_replace(Some((o.id.clone(), n)));
                }
                Ok::<_, &'static str>(())
            };
            // A disk failure stops the read immediately. A network failure
            // must let the in-flight write finish before saving the prefix.
            let read_ahead = async {
                Ok(tokio::select! {
                    biased;
                    _ = &mut disconnected => Err("interrupted"),
                    read = self.payload(DATA_IDLE, stream.read_into(&mut next)) => read,
                })
            };
            let ((), following) = tokio::try_join!(write, read_ahead)?;
            std::mem::swap(&mut buf, &mut next);
            read = following;
        }
        if part.bytes != o.size {
            return Err("length");
        }
        if hex::encode(part.digest.clone().finalize()) != o.sha256 {
            return Err("hash");
        }
        step(30, file.flush()).await?;
        Ok(())
    }

    pub(super) async fn publish(
        &self,
        offer: Offer,
        part: Partial,
        commit: Commit,
    ) -> Result<SavedDestination> {
        let conf = self.c.clone();
        let guard = commit.clone();
        let destination = self.destination.clone();
        let budget = verification_timeout(offer.size) * SECOND;
        let (started, recovery_offer) = (Instant::now(), offer.clone());
        let trees = self.trees.clone();
        let peer = self.peer.peer_id();
        let mut publication = tokio::task::spawn_blocking(move || {
            storage::publish(
                part.file,
                &conf,
                &offer,
                &guard,
                destination.as_deref(),
                &trees,
                peer,
            )
        });
        match timeout(budget, &mut publication).await {
            Ok(done) => done.unwrap_or(Err("io")),
            Err(_) if commit.try_cancel() => Err("expired"),
            Err(_) => {
                // The platform operation has started and may still save the
                // file. Stop waiting on the link and retain any eventual receipt.
                if let Some(recovery) = self.recovery.clone() {
                    let peer = self.peer.peer_id();
                    let inbox = self.c.inbox.clone();
                    let external = self.destination.is_some();
                    tokio::spawn(async move {
                        if matches!(publication.await, Ok(Ok(_))) {
                            recovery.remember_late_saved(
                                peer,
                                inbox,
                                external,
                                recovery_offer,
                                started,
                            );
                        }
                    });
                }
                Err("outcome_unknown")
            }
        }
    }

    pub(super) async fn send_receipt(&self, mut pipe: Pipe, status: Value) {
        let sent = self
            .peer
            .with_default_timeout(RECEIPT_IO * SECOND, async {
                pipe.write_all(&status.to_string().into_bytes()).await?;
                pipe.finish().await?;
                // A rejected or cancelled stream can still have bytes in flight.
                // Dropping on the first byte resets TCP and can erase the reverse
                // receipt. Drain to FIN or abandonment under the original deadline.
                if status["state"] != "saved" {
                    let mut discard = [0; 8192];
                    while let Ok(1..) = pipe.read_into(&mut discard).await {}
                }
                Ok::<_, peer_runtime::Error>(())
            })
            .await;
        if status["state"] == "saved" && !matches!(sent, Ok(Ok(()))) {
            self.peer.close();
        }
    }
}

// Per network operation, never a wall-clock limit on the file.
const DATA_IDLE: u32 = 60;
const RECEIPT_IO: u32 = 5;
async fn step<T, E>(limit: u32, f: impl Future<Output = std::result::Result<T, E>>) -> Result<T> {
    timeout(limit * SECOND, f)
        .await
        .map_err(|_| "expired")?
        .map_err(|_| "io")
}
// The peer verifies and may copy the file again before acknowledging FIN.
// Only bound this final phase. Active transfers already have per-I/O timeouts.
fn verification_timeout(size: u64) -> u32 {
    30 + (size / (2 * 1024 * 1024)).min(3600) as u32
}

pub(super) fn saved(v: &Value, o: &Offer) -> bool {
    v["state"] == "saved" && v["size"] == o.size && v["sha256"] == o.sha256
}

async fn active_io<T, E>(
    peer: Option<&ConnectedPeer>,
    mut state: watch::Receiver<[bool; 2]>,
    mut remaining: Duration,
    io: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    tokio::pin!(io);
    loop {
        state
            .wait_for(|bits| !bits[0] && !bits[1])
            .await
            .map_err(|_| "io")?;
        let since = Instant::now();
        let timed = async {
            match peer {
                Some(peer) => peer.with_default_timeout(remaining, &mut io).await,
                None => timeout(remaining, &mut io).await,
            }
        };
        tokio::select! {
            biased;
            changed = state.changed() => {
                changed.map_err(|_| "io")?;
                remaining = remaining.saturating_sub(since.elapsed());
                if remaining.is_zero() {
                    return Err("expired");
                }
            }
            result = timed => {
                return result.map_err(|_| "expired")?.map_err(|_| "io");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn pauses_freeze_but_do_not_renew_the_idle_budget() {
    let (tx, rx) = watch::channel([false; 2]);
    let start = Instant::now();
    let task = tokio::spawn(active_io(
        None,
        rx,
        60 * SECOND,
        std::future::pending::<Result<()>>(),
    ));
    tokio::task::yield_now().await;
    tokio::time::advance(40 * SECOND).await;
    tx.send_replace([false, true]);
    tokio::task::yield_now().await;
    tokio::time::advance(100 * SECOND).await;
    tx.send_replace([false; 2]);
    assert_eq!(task.await.unwrap(), Err("expired"));
    assert_eq!(start.elapsed(), 160 * SECOND);
}
