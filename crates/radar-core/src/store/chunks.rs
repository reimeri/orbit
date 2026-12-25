use super::*;
use crate::CancellationToken;

pub(super) const TARGET: usize = 256 * 1024;

impl Store {
    pub fn migrate_transcripts(&self, cancel: &CancellationToken) -> Result<()> {
        let reader = self.read_connection()?;
        if reader.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= 1 {
            return Ok(());
        }
        let sessions = reader
            .prepare("SELECT DISTINCT session FROM entries ORDER BY session")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in &sessions {
            loop {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                let mut db = self.writer(Priority::Background);
                let tx = db.transaction()?;
                let start = tail_start(&tx, id)?;
                let sealed = seal_one(&tx, id, start)?;
                tx.commit()?;
                if sealed.is_none() {
                    break;
                }
            }
        }
        for id in &sessions {
            loop {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                let db = self.writer(Priority::Background);
                let removed = db
                    .prepare_cached(
                        "DELETE FROM entries WHERE session=?1 AND position < (
                        SELECT end_position FROM entry_chunks WHERE session=?1 AND position=(
                            SELECT min(position) FROM entries WHERE session=?1
                        )
                    )",
                    )?
                    .execute([id])?;
                if removed == 0 {
                    break;
                }
            }
        }
        self.writer(Priority::Background)
            .pragma_update(None, "user_version", 1)?;
        self.checkpoint_wal()
    }
}

pub(super) fn tail_start(db: &Connection, id: &str) -> Result<usize> {
    Ok(db
        .prepare_cached(
            "SELECT end_position FROM entry_chunks WHERE session=?1 ORDER BY position DESC LIMIT 1",
        )?
        .query_row([id], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}

fn seal_one(db: &Connection, id: &str, start: usize) -> Result<Option<usize>> {
    let mut query = db.prepare_cached(
        "SELECT position,data FROM entries WHERE session=?1 AND position>=?2
         AND position < (SELECT max(position) FROM entries WHERE session=?1) ORDER BY position",
    )?;
    let mut rows = query.query(params![id, start])?;
    let mut end = start;
    let mut json = Vec::from(b"[");
    while json.len() < TARGET {
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        anyhow::ensure!(
            row.get::<_, usize>(0)? == end,
            "Invalid transcript position in session {id}"
        );
        if end != start {
            json.push(b',');
        }
        json.extend_from_slice(row.get_ref(1)?.as_str()?.as_bytes());
        end += 1;
    }
    json.push(b']');
    let data = zstd::bulk::compress(&json, 1)?;
    db.prepare_cached("INSERT INTO entry_chunks VALUES (?1,?2,?3,?4)")?
        .execute(params![id, start, end, data])?;
    Ok(Some(end))
}

pub(super) fn write(
    db: &Connection,
    session: &Session,
    previous_len: usize,
    mut prepared: PreparedHistory,
) -> Result<()> {
    let id = &session.id;
    if prepared.replace {
        db.execute("DELETE FROM entry_chunks WHERE session=?1", [id])?;
    } else if prepared.changes.is_empty() {
        return Ok(());
    }
    let mut tail = tail_start(db, id)?;
    let mut changed = BTreeSet::new();
    for &(index, _) in &prepared.changes {
        if index < tail {
            let range = db.prepare_cached(
                "SELECT position,end_position FROM entry_chunks WHERE session=?1 AND position<=?2
                 ORDER BY position DESC LIMIT 1",
            )?.query_row(params![id, index], |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?)))?;
            changed.insert(range);
        }
    }
    for (start, end) in changed {
        let entries: Vec<_> = session.entries.range(start).take(end - start).collect();
        let data = zstd::bulk::compress(&serde_json::to_vec(&entries)?, 1)?;
        db.prepare_cached("UPDATE entry_chunks SET data=?3 WHERE session=?1 AND position=?2")?
            .execute(params![id, start, data])?;
    }
    prepared.changes.retain(|(index, _)| *index >= tail);
    write_prepared_history(db, "entries", id, &prepared)?;
    let len = session.entries.len();
    if len > 1 && (prepared.replace || len > previous_len) {
        let start = tail;
        while let Some(end) = seal_one(db, id, tail)? {
            tail = end;
            if !prepared.replace {
                break;
            }
        }
        if tail > start {
            db.prepare_cached(
                "DELETE FROM entries WHERE session=?1 AND position>=?2 AND position<?3",
            )?
            .execute(params![id, start, tail])?;
        }
    }
    Ok(())
}
