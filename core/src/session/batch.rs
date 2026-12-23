//! One decision covers only the ordered offers in this authenticated session.
use super::*;
use std::collections::HashSet;

pub(super) struct Grant {
    files: VecDeque<Offer>,
    pub(super) since: Instant,
}

impl Ledger {
    pub(super) fn expire_batch(&mut self) -> bool {
        if self.active.is_none()
            && self
                .batch
                .as_ref()
                .is_some_and(|g| g.since.elapsed() >= 90 * SECOND)
        {
            self.batch = None;
            return true;
        }
        false
    }
    pub(super) fn authorize_item(&mut self, offered: &Offer) -> Result<bool> {
        let Some(mut grant) = self.batch.take() else {
            return Ok(false);
        };
        if grant.since.elapsed() > 90 * SECOND {
            return Err("expired");
        }
        if grant.files.pop_front().as_ref() != Some(offered) {
            return Err("mismatch");
        }
        if !grant.files.is_empty() {
            self.batch = Some(grant);
        }
        Ok(true)
    }
}

fn manifest(text: &str, id: &str, kindle: bool) -> Result<(VecDeque<Offer>, u64)> {
    let files: VecDeque<Offer> = serde_json::from_str(text).map_err(|_| wire::BAD)?;
    if files.is_empty() {
        return Err(wire::BAD);
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for o in &files {
        if !wire::is_hex(&o.id, 32)
            || !wire::is_hex(&o.sha256, 64)
            || o.id == id
            || !seen.insert(o.id.as_str())
        {
            return Err(wire::BAD);
        }
        book::check_offer(&o.name, &o.kind, o.size, kindle)?;
        total = total
            .checked_add(o.size)
            .filter(|n| *n <= wire::MAX)
            .ok_or("too_large")?;
    }
    Ok((files, total))
}

impl App {
    pub(super) fn incoming_batch(
        self: &Arc<Self>,
        ledger: &mut Ledger,
        request: &Value,
        id: &str,
        jobs: &mut JoinSet<bool>,
    ) -> std::result::Result<Value, oneshot::Receiver<Value>> {
        if ledger.active.is_some() || ledger.batch.is_some() {
            return Ok(wire::fail(id, "busy"));
        }
        let (files, total) = match manifest(
            request["manifest"].as_str().unwrap(),
            id,
            self.c.kindle_route(),
        ) {
            Ok(x) => x,
            Err(e) => return Ok(wire::fail(id, e)),
        };
        if files.iter().any(|o| ledger.find(&o.id).is_some()) {
            return Ok(wire::fail(id, "conflict"));
        }
        let summary = Offer {
            id: id.into(),
            name: format!("{} 个文件", files.len()),
            kind: "batch".into(),
            sha256: String::new(),
            size: total,
        };
        let (tx, decision) = oneshot::channel();
        let (mut cancel, _) = match ledger.reserve(id, Some(summary.clone()), Some(tx)) {
            Ok(v) => v,
            Err(e) => return Ok(wire::fail(id, e)),
        };
        let app = self.clone();
        let (answer, rx) = oneshot::channel();
        self.update(Update::BatchOffer {
            summary: summary.clone(),
            names: files.iter().map(|o| o.name.clone()).collect(),
        });
        jobs.spawn(async move {
            let id = &summary.id;
            let approved = tokio::select! {
                biased;
                _=cancel.changed()=>Err("cancelled"),
                result=async {
                    match timeout(60*SECOND,decision).await {
                        Ok(Ok(true))=>{
                            let c = app.c.clone();
                            let destination = app.destination.clone();
                            tokio::task::spawn_blocking(move || {
                                storage::check_space(&c, total, destination.as_deref())
                            }).await.unwrap_or(Err("io"))
                        },
                        Ok(Ok(false))=>Err("rejected"),
                        _=>Err("expired")
                    }
                }=>result,
            };
            let mut l = app.ledger();
            let approved = if *cancel.borrow() {
                Err("cancelled")
            } else {
                approved
            };
            l.active.take();
            let result = match approved {
                Ok(()) => {
                    l.batch = Some(Grant {
                        files,
                        since: Instant::now(),
                    });
                    wire::ok(id)
                }
                Err(e) => {
                    app.update(Update::TransferError(e.into()));
                    wire::fail(id, e)
                }
            };
            l.record(id, Value::Null);
            let _ = answer.send(result);
            false
        });
        Err(rx)
    }
    pub(super) async fn send_batch(&self, batch: Command, id: &str) -> Result<()> {
        let kindle = self.c.kindle_route();
        // Keep validated handles open. A path replacement cannot change the accepted manifest.
        let mut prepared = Vec::new();
        let sources: Vec<_> = match batch {
            Command::Batch(paths) => paths.into_iter().map(Command::File).collect(),
            Command::BatchHandles(items) => items
                .into_iter()
                .map(|(name, file)| Command::Handle(name, file))
                .collect(),
            _ => return Err(wire::BAD),
        };
        if sources.is_empty() {
            return Err(wire::BAD);
        }
        for source in sources {
            let item = tokio::task::spawn_blocking(move || {
                let (name, mut file) = match source {
                    Command::File(path) => storage::source(&path)?,
                    Command::Handle(name, file) => (name, file),
                    _ => unreachable!(),
                };
                let offer = book::validate_for(&name, &mut file, kindle)?;
                Ok::<_, &'static str>((file, offer))
            })
            .await
            .map_err(|_| "io")??;
            prepared.push(item);
        }
        self.update(Update::Waiting);
        if prepared.len() > 1 {
            let manifest =
                serde_json::to_string(&prepared.iter().map(|(_, o)| o).collect::<Vec<_>>())
                    .map_err(|_| wire::BAD)?;
            rpc(
                &self.peer,
                json!({"v":2,"op":"batch.offer","id":id,"manifest":manifest}),
                70,
            )
            .await?;
        }
        for (file, o) in prepared {
            self.send_prepared(file, &o).await?;
            self.ledger().record(&o.id, Value::Null);
            self.update(Update::Sent(o.name));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grants_are_exact_single_use_and_ordered() {
        let a = Offer {
            id: "aa".repeat(16),
            name: "a.pdf".into(),
            size: 2,
            kind: "pdf".into(),
            sha256: "ff".repeat(32),
        };
        let b = Offer {
            id: "bb".repeat(16),
            name: "b.pdf".into(),
            ..a.clone()
        };
        let encode = |a: &Offer, b: &Offer| serde_json::to_string(&[a, b]).unwrap();
        assert!(manifest(&encode(&a, &a), "", true).is_err());
        let (files, total) = manifest(&encode(&a, &b), "", true).unwrap();
        assert_eq!(total, 4);
        let grant = || {
            Some(Grant {
                files: files.clone(),
                since: Instant::now(),
            })
        };
        let mut ledger = Ledger {
            batch: grant(),
            ..Ledger::default()
        };
        assert!(!ledger.expire_batch());
        ledger.batch.as_mut().unwrap().since -= 91 * SECOND;
        assert!(ledger.expire_batch());
        assert!(!ledger.expire_batch());
        ledger.batch = grant();
        assert_eq!(ledger.authorize_item(&b), Err("mismatch"));
        assert_eq!(ledger.authorize_item(&a), Ok(false));
        ledger.batch = grant();
        assert_eq!(ledger.authorize_item(&a), Ok(true));
        assert_eq!(ledger.authorize_item(&b), Ok(true));
        assert_eq!(ledger.authorize_item(&b), Ok(false));
        let bad = Offer {
            kind: "file".into(),
            name: "b.epub".into(),
            ..b
        };
        assert!(manifest(&encode(&a, &bad), "", true).is_err());
    }
}
