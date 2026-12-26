use super::*;

impl Book {
    pub(super) fn load(db: &SqliteStore) -> io::Result<Self> {
        db.read(|conn| {
            conn.execute_batch("CREATE TABLE IF NOT EXISTS diagnostic_state(
                id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL, sequence INTEGER NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS diagnostics(
                seq INTEGER PRIMARY KEY, time INTEGER NOT NULL, task INTEGER, elapsed INTEGER,
                code TEXT NOT NULL, detail TEXT, bytes INTEGER, size INTEGER, count INTEGER,
                item INTEGER, attempt INTEGER, source TEXT, message TEXT, debug TEXT, io_kind TEXT,
                os_code INTEGER, peer_code INTEGER
            ) STRICT;
            CREATE TABLE IF NOT EXISTS diagnostic_causes(
                seq INTEGER NOT NULL REFERENCES diagnostics(seq) ON DELETE CASCADE,
                position INTEGER NOT NULL, message TEXT NOT NULL, PRIMARY KEY(seq,position)
            ) STRICT;")?;
            let mut book = Book::default();
            let mut state = conn.prepare("SELECT enabled,sequence FROM diagnostic_state WHERE id=1")?;
            if let Some(row) = state.query([])?.next()? {
                book.enabled = row.get(0)?;
                book.sequence = row.get(1)?;
            }
            let mut causes = conn.prepare("SELECT message FROM diagnostic_causes WHERE seq=? ORDER BY position")?;
            let mut entries = conn.prepare("SELECT seq,time,task,elapsed,code,detail,bytes,size,count,
                item,attempt,source,message,debug,io_kind,os_code,peer_code FROM diagnostics ORDER BY seq DESC LIMIT ?")?;
            let mut rows = entries.query([LIMIT])?;
            while let Some(row) = rows.next()? {
                let seq = row.get(0)?;
                let failure = match row.get(11)? {
                    None => None,
                    Some(source) => Some(Failure {
                        source, message:row.get(12)?,debug:row.get(13)?,io_kind:row.get(14)?,
                        os_code:row.get(15)?,peer_code:row.get(16)?,
                        causes:causes.query_map([seq],|r| r.get(0))?.collect::<sql::Result<_>>()?,
                    }),
                };
                book.entries.push_front(Entry {
                    seq, time:row.get(1)?, task:row.get(2)?, elapsed_ms:row.get(3)?,
                    code:Code::from_key(&row.get::<_,String>(4)?)?, detail:row.get(5)?,
                    metrics:Metrics {bytes:row.get(6)?,size:row.get(7)?,count:row.get(8)?,
                        index:row.get(9)?,attempt:row.get(10)?},
                    failure,
                });
            }
            Ok(book)
        })
    }

    // Entries are immutable. Append only new events and trim the ring in the
    // same transaction as the sequence number and opt-in preference.
    pub(super) fn save(&self, db: &SqliteStore) -> io::Result<()> {
        db.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO diagnostic_state VALUES(1,?,?)",
                params![self.enabled, self.sequence],
            )?;
            let start = self.entries.front().map_or(self.sequence + 1, |e| e.seq);
            tx.execute("DELETE FROM diagnostics WHERE seq<?", [start])?;
            let last: u64 =
                tx.query_row("SELECT coalesce(max(seq),0) FROM diagnostics", [], |r| {
                    r.get(0)
                })?;
            let mut event =
                tx.prepare("INSERT INTO diagnostics VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
            let mut cause = tx.prepare("INSERT INTO diagnostic_causes VALUES(?,?,?)")?;
            for e in self.entries.iter().filter(|e| e.seq > last) {
                let m = e.metrics;
                let f = e.failure.as_ref();
                event.execute(params![
                    e.seq,
                    e.time,
                    e.task,
                    e.elapsed_ms,
                    e.code.key(),
                    e.detail,
                    m.bytes,
                    m.size,
                    m.count,
                    m.index,
                    m.attempt,
                    f.map(|v| &v.source),
                    f.map(|v| &v.message),
                    f.and_then(|v| v.debug.as_ref()),
                    f.and_then(|v| v.io_kind.as_ref()),
                    f.and_then(|v| v.os_code),
                    f.and_then(|v| v.peer_code)
                ])?;
                if let Some(failure) = f {
                    for (pos, message) in failure.causes.iter().enumerate() {
                        cause.execute(params![e.seq, pos, message])?;
                    }
                }
            }
            Ok(())
        })
    }
}
