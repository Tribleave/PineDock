// SPDX-License-Identifier: MIT
use super::*;

impl Journal {
    pub(in crate::pairing) fn has_moves(&self) -> Result<bool> {
        sql(self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM moves WHERE key=?1)",
            [&self.key],
            |r| r.get(0),
        ))
    }

    /// A move may cross an event region boundary. Check indexed identities
    /// before promoting an apparent addition to an upload or download.
    pub(in crate::pairing) fn possible_move(
        &self,
        disk: &BTreeMap<String, Local>,
        cloud: &BTreeMap<String, Node>,
        old: &BTreeMap<String, Base>,
    ) -> Result<bool> {
        let mut by_id = sql(self
            .db
            .prepare("SELECT EXISTS (SELECT 1 FROM files WHERE key=? AND id=?)"))?;
        let mut by_inode = sql(self
            .db
            .prepare("SELECT EXISTS (SELECT 1 FROM file_state WHERE key=? AND inode=?)"))?;
        for (path, n) in cloud {
            if old.get(path).is_none_or(|b| b.id != n.id)
                && sql(by_id.query_row(params![self.key, n.id], |r| r.get::<_, bool>(0)))?
            {
                return Ok(true);
            }
        }
        for (path, entry) in disk {
            if let Local::File { ino, .. } | Local::Directory(ino) = entry
                && old.get(path).is_none_or(|b| b.inode != Some(*ino))
                && sql(
                    by_inode.query_row(params![self.key, ino.to_string()], |r| r.get::<_, bool>(0))
                )?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn moves(&self) -> Result<Vec<Change>> {
        let mut stmt = sql(self
            .db
            .prepare("SELECT path,plan FROM moves WHERE key=? ORDER BY path"))?;
        let mut rows = sql(stmt.query([&self.key]))?;
        let mut result = Vec::new();
        while let Some(r) = sql(rows.next())? {
            let c: Change =
                serde_json::from_str(&sql(r.get::<_, String>(1))?).map_err(|_| CHANGED)?;
            c.validate()?;
            if c.path != sql(r.get::<_, String>(0))? {
                return Err(CHANGED.into());
            }
            result.push(c);
        }
        Ok(result)
    }

    pub(super) fn begin_move(&self, c: &Change) -> Result<()> {
        let record = serde_json::to_string(c).map_err(|_| CHANGED)?;
        sql(self.db.execute(
            "INSERT INTO moves VALUES(?,?,?)",
            params![self.key, c.path, record],
        ))?;
        Ok(())
    }

    /// Drop the old names, publish the *whole* new subtree, and retire the
    /// intent in one transaction. No partial rewrite survives a power loss.
    pub(super) fn finish_move(
        &mut self,
        c: &Change,
        old: &BTreeMap<String, Base>,
        new: &[(String, Base)],
        pending: bool,
    ) -> Result<()> {
        let tx = sql(self.db.transaction())?;
        for (path, b) in branch(old, &c.path) {
            let removed = sql(tx.execute(
                "DELETE FROM files WHERE key=? AND path=? AND id=? AND version=?",
                params![self.key, path, b.id, b.version],
            ))?;
            if removed != 1 {
                return Err(CHANGED.into());
            }
            sql(tx.execute(
                "DELETE FROM file_state WHERE key=? AND path=?",
                params![self.key, path],
            ))?;
            sql(tx.execute(
                "DELETE FROM holds WHERE key=? AND path=?",
                params![self.key, path],
            ))?;
        }
        for (path, b) in new {
            Self::save(&tx, &self.key, path, b)?;
        }
        if pending
            && sql(tx.execute(
                "DELETE FROM moves WHERE key=? AND path=?",
                params![self.key, c.path],
            ))? != 1
        {
            return Err(CHANGED.into());
        }
        sql(tx.commit())
    }
}

impl Plan {
    pub(in crate::pairing) fn recheck_intents(&self) -> Result<()> {
        if let Some(j) = &self.journal
            && hash(&(j.holds(None)?, j.moves()?))? != self.changes.state
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}
