//! Local writer state and exact unpublished bytes are durable, unlike a
//! disposable read cache. The transport must publish immutably and read back.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::TransactionBehavior;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS writers (
            vault TEXT PRIMARY KEY NOT NULL, device TEXT NOT NULL,
            seq INTEGER NOT NULL DEFAULT 0, digest TEXT
         );
         CREATE TABLE IF NOT EXISTS outbox (
            vault TEXT NOT NULL, seq INTEGER NOT NULL, digest TEXT NOT NULL,
            body BLOB NOT NULL, PRIMARY KEY(vault,seq)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS checkpoint_parts (
            vault TEXT NOT NULL, device TEXT NOT NULL, seq INTEGER NOT NULL,
            body BLOB NOT NULL, PRIMARY KEY(vault,device,seq)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS observed_assets (
             vault TEXT NOT NULL, game TEXT NOT NULL, field TEXT NOT NULL,
             value BLOB NOT NULL, PRIMARY KEY(vault,game,field)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

fn writer(db: &Connection, vault: &str) -> Result<(String, i64, Option<String>)> {
    let existing = db
        .query_row(
            "SELECT device,seq,digest FROM writers WHERE vault=?",
            [vault],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((device, seq, digest)) = existing {
        // A copied profile may receive new remote events under its own
        // identity. Never silently start writing on the other copy's chain.
        let latest = db.query_row(
            "SELECT seq,digest FROM events WHERE vault=? AND device=? ORDER BY seq DESC LIMIT 1",
            params![vault,device], |r| Ok((r.get::<_,i64>(0)?,Some(r.get::<_,String>(1)?))),
        ).optional()?.unwrap_or((0,None));
        ensure!(
            seq == latest.0 && digest == latest.1,
            "Local writer history diverged"
        );
        return Ok((device, seq, digest));
    }
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow::anyhow!("Could not generate writer ID"))?;
    let device = hex::encode(random);
    db.execute(
        "INSERT INTO writers(vault,device) VALUES(?,?)",
        params![vault, device],
    )?;
    Ok((device, 0, None))
}

enum Intent<'a> {
    Edit,
    Seed,
    Observe,
    Resolve(&'a [String]),
}

impl Journal {
    pub fn enqueue(&mut self, game: &str, update: Update) -> Result<()> {
        self.enqueue_batch(&[(game.into(), update)])
    }

    /// A batch commits all projected edits and their immutable payloads or none.
    pub fn enqueue_batch(&mut self, edits: &[(String, Update)]) -> Result<()> {
        self.write_batch(edits, Intent::Edit)?;
        Ok(())
    }

    /// Consume verified local receipts once. Accepting a remote reference
    /// never changes what this device last backed up. Persist both the
    /// observation and any new journal record in the same transaction.
    pub fn observe_assets(&mut self, edits: &[(String, Update)]) -> Result<usize> {
        self.write_batch(edits, Intent::Observe)
    }

    /// Re-running a legacy import must never supersede a newer edit.
    pub fn seed_batch(&mut self, edits: &[(String, Update)]) -> Result<usize> {
        self.write_batch(edits, Intent::Seed)
    }

    /// Require the exact alternatives presented to the user, sorted by digest.
    pub fn resolve(&mut self, game: &str, update: Update, reviewed: &[String]) -> Result<()> {
        self.write_batch(&[(game.into(), update)], Intent::Resolve(reviewed))?;
        Ok(())
    }

    fn write_batch(&mut self, edits: &[(String, Update)], intent: Intent<'_>) -> Result<usize> {
        if edits.is_empty() {
            return Ok(0);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let vault = &self.vault;
        let (device, mut seq, mut previous) = writer(&tx, vault)?;
        let mut written = 0;
        for (game, update) in edits {
            let field = update.field();
            let value = serde_json::to_vec(update)?;
            let mut stmt = tx.prepare_cached(
                "SELECT digest,value FROM events WHERE vault=? AND game=? AND field=?
                 AND current=1 ORDER BY digest LIMIT 129",
            )?;
            let mut parents = Vec::new();
            let mut current = None;
            let mut rows = stmt.query(params![vault, game, field])?;
            while let Some(row) = rows.next()? {
                parents.push(row.get::<_, String>(0)?);
                current = Some(row.get::<_, Vec<u8>>(1)?);
            }
            let identical = current.as_ref() == Some(&value);
            match intent {
                Intent::Observe => {
                    ensure!(hex_id(game, 32), "Invalid game identity");
                    match update {
                        Update::Asset { slot, digest } => {
                            slot.validate()?;
                            ensure!(hex_id(digest, 64), "Invalid asset identity");
                        }
                        Update::Launch { slot, settings } => {
                            slot.validate()?;
                            settings.validate()?;
                            ensure!(
                                matches!(slot, Asset::Engine(_) | Asset::Runtime(_)),
                                "Invalid engine slot"
                            );
                        }
                        _ => anyhow::bail!("Expected an asset or engine settings"),
                    }
                    ensure!(parents.len() <= 1, "Review asset conflicts first");
                    let prior: Option<Vec<u8>> = tx.query_row(
                        "SELECT value FROM observed_assets WHERE vault=? AND game=? AND field=?",
                        params![vault, game, field], |r| r.get(0)
                    ).optional()?;
                    if prior.as_ref() == Some(&value) {
                        continue;
                    }
                    tx.execute(
                        "INSERT OR REPLACE INTO observed_assets(vault,game,field,value) VALUES(?,?,?,?)",
                        params![vault, game, field, value],
                    )?;
                    // Initial adoption of a pre-existing installation is
                    // never evidence that it supersedes another device.
                    if identical || (prior.is_none() && current.is_some()) {
                        continue;
                    }
                    if prior != current {
                        // The cloud changed independently. Keep both heads
                        // for explicit review, even when already pulled.
                        parents.clear();
                    }
                }
                Intent::Seed if !parents.is_empty() => continue,
                Intent::Resolve(ids) => ensure!(
                    ids.len() > 1 && ids == parents,
                    "Conflict changed since review"
                ),
                _ => {
                    ensure!(
                        parents.len() <= 1,
                        "Resolve conflicting values before editing"
                    );
                    if identical {
                        continue;
                    }
                }
            }
            seq = seq.checked_add(1).context("Writer sequence exhausted")?;
            let change = Change {
                schema: 1,
                vault: vault.clone(),
                device: device.clone(),
                sequence: seq,
                previous,
                game: game.clone(),
                parents,
                update: update.clone(),
            };
            let (path, body) = change.encode()?;
            let digest = Key::parse(&path)?.digest;
            if !change.parents.is_empty() {
                tx.execute(
                    "UPDATE events SET current=0 WHERE vault=? AND game=? AND field=? AND current=1",
                    params![vault, game, field],
                )?;
            }
            tx.execute(
                "INSERT INTO events(vault,device,seq,digest,game,field,value) VALUES(?,?,?,?,?,?,?)",
                params![vault,device,seq,digest,game,field,value],
            )?;
            tx.execute(
                "INSERT INTO outbox(vault,seq,digest,body) VALUES(?,?,?,?)",
                params![vault, seq, digest, body],
            )?;
            previous = Some(digest);
            written += 1;
        }
        tx.execute(
            "UPDATE writers SET seq=?,digest=? WHERE vault=?",
            params![seq, previous, vault],
        )?;
        tx.commit()?;
        Ok(written)
    }

    pub fn pending_count(&self) -> Result<usize> {
        let n: i64 = self.db.query_row(
            "SELECT count(*) FROM outbox WHERE vault=?",
            [&self.vault],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n)?)
    }

    /// Publish oldest first. No transaction spans network I/O. A crash after
    /// upload but before local acknowledgement retries the same key and bytes.
    pub fn flush(
        &mut self,
        mut publish: impl FnMut(&str, &[u8]) -> Result<Vec<u8>>,
    ) -> Result<usize> {
        let mut acked = 0;
        while let Some((seq, digest, body)) = self
            .db
            .query_row(
                "SELECT seq,digest,body FROM outbox WHERE vault=? ORDER BY seq LIMIT 1",
                [&self.vault],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .optional()?
        {
            ensure!(
                body.len() <= LIMIT && hex::encode(Sha256::digest(&body)) == digest,
                "Damaged pending record"
            );
            let change: Change = serde_json::from_slice(&body)?;
            change.validate()?;
            ensure!(
                change.vault == self.vault && change.sequence == seq,
                "Pending record identity mismatch"
            );
            let key = Key {
                device: change.device,
                sequence: seq,
                digest,
            };
            ensure!(known(&self.db, &self.vault, &key)?, "Missing local edit");
            let bytes = publish(&key.path(), &body)?;
            ensure!(bytes == body, "Published change failed readback");
            // Stage only confirmed local metadata. A lost ACK is retried
            // unchanged. Never checkpoint a private outbox or writer state.
            let tx = self.db.transaction()?;
            let n = tx.execute(
                "DELETE FROM outbox WHERE vault=? AND seq=? AND digest=?",
                params![self.vault, seq, key.digest],
            )?;
            if n > 0 {
                // Limit the optional retry buffer to the active range and
                // eight sealed ranges. The original edits are never pruned.
                let range = discovery::RANGE;
                if seq % range == 1 && seq > 8 * range {
                    tx.execute(
                        "DELETE FROM checkpoint_parts WHERE vault=? AND device=? AND seq<=?",
                        params![self.vault, key.device, seq - 1 - 8 * range],
                    )?;
                }
                tx.execute(
                    "INSERT INTO checkpoint_parts(vault,device,seq,body) VALUES(?,?,?,?)",
                    params![self.vault, key.device, seq, body],
                )?;
            }
            tx.commit()?;
            acked += n;
        }
        Ok(acked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VAULT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const GAME: &str = "cccccccccccccccccccccccccccccccc";

    #[test]
    fn launch_replay_is_scoped_and_validated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut a = Journal::open(&dir.path().join("a"), VAULT)?;
        let mut b = Journal::open(&dir.path().join("b"), VAULT)?;
        let setting = |args: &str, env: &str| Update::Launch {
            slot: Asset::Engine("Game".into()),
            settings: LaunchSettings {
                arguments: args.into(),
                environment: env.into(),
                beside_engine: true,
                config: None,
            },
        };
        for invalid in [
            setting("/Users/me/private", ""),
            setting("--token", ""),
            setting("", "DYLD_INSERT_LIBRARIES=plugin"),
            setting("", "API_KEY=secret"),
        ] {
            assert!(a.enqueue(GAME, invalid).is_err());
        }
        let mut invalid = setting("--fullscreen", "");
        if let Update::Launch { settings, .. } = &mut invalid {
            settings.config = Some(super::super::EngineConfig {
                mode: super::super::LaunchMode::Executable,
                rule: String::new(),
                saves: super::super::SaveSettings {
                    key: "../private".into(),
                    ..Default::default()
                },
            });
        }
        assert!(a.enqueue(GAME, invalid).is_err());
        let first = setting("--data\n{data}", "GLUE5_GAME_DIR={data}");
        let second = setting("--fullscreen", "SDL_RENDER_VSYNC=1");
        a.enqueue(GAME, first)?;
        a.enqueue(GAME, second.clone())?;
        let mut files = std::collections::BTreeMap::new();
        a.flush(|k, bytes| {
            files.insert(k.to_owned(), bytes.to_vec());
            Ok(bytes.to_vec())
        })?;
        assert_eq!(
            b.pull(files.keys().map(String::as_str), |k| Ok(files[k].clone()))?,
            2
        );
        assert_eq!(b.heads(GAME)?[0].1, second);
        Ok(())
    }
    #[test]
    fn lost_ack_replays_exact_bytes_and_keeps_writer_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("local.db");
        let mut mac = Journal::open(&path, VAULT)?;
        mac.enqueue(GAME, Update::Title("Game".into()))?;
        let mut attempted = None;
        assert!(
            mac.flush(|path, bytes| {
                attempted = Some((path.to_owned(), bytes.to_vec()));
                anyhow::bail!("connection lost after upload")
            })
            .is_err()
        );
        drop(mac);
        let mut other = Journal::open(&path, OTHER)?;
        assert_eq!(other.pending_count()?, 0);
        other.enqueue(GAME, Update::Favorite(false))?;
        let mut other_id = String::new();
        other.flush(|key, b| {
            other_id = Key::parse(key)?.device;
            Ok(b.to_vec())
        })?;
        let mut mac = Journal::open(&path, VAULT)?;
        mac.enqueue(GAME, Update::Favorite(true))?;
        assert!(mac.flush(|_, _| Ok(vec![])).is_err());
        assert_eq!(mac.pending_count()?, 2);
        let mut published = Vec::new();
        assert_eq!(
            mac.flush(|key, b| {
                published.push((key.to_owned(), b.to_vec()));
                Ok(b.to_vec())
            })?,
            2
        );
        assert_eq!(attempted.as_ref(), published.first());
        let writer = Key::parse(&published[0].0)?.device;
        assert_ne!(writer, other_id);
        assert_eq!(writer, Key::parse(&published[1].0)?.device);
        assert_eq!(mac.pending_count()?, 0);
        let mut peer = Journal::open(Path::new(":memory:"), VAULT)?;
        peer.pull(published.iter().map(|(p, _)| p.as_str()), |key| {
            Ok(published.iter().find(|(p, _)| p == key).unwrap().1.clone())
        })?;
        assert_eq!(mac.heads(GAME)?, peer.heads(GAME)?);
        Ok(())
    }

    #[test]
    fn all_or_nothing_seeding_and_protected_reimport() -> Result<()> {
        let mut db = Journal::open(Path::new(":memory:"), VAULT)?;
        let mut edits = vec![
            (GAME.into(), Update::Title("Original".into())),
            (GAME.into(), Update::GameData("bad".into())),
        ];
        assert!(db.enqueue_batch(&edits).is_err());
        assert_eq!(db.pending_count()?, 0);
        assert!(db.heads(GAME)?.is_empty());
        edits[1].1 = Update::Favorite(false);
        assert_eq!(db.seed_batch(&edits)?, 2);
        db.enqueue(GAME, Update::Favorite(true))?;
        db.enqueue(GAME, Update::Favorite(true))?;
        let newer = db.heads(GAME)?;
        assert_eq!(db.seed_batch(&edits)?, 0);
        assert_eq!(db.heads(GAME)?, newer);
        assert_eq!(db.pending_count()?, 3);
        db.db
            .execute("UPDATE outbox SET body=x'00' WHERE seq=2", [])?;
        assert!(db.flush(|_, bytes| Ok(bytes.to_vec())).is_err());
        assert_eq!(db.pending_count()?, 2);
        Ok(())
    }

    #[test]
    fn concurrent_edits_need_current_reviewed_heads() -> Result<()> {
        let mut mac = Journal::open(Path::new(":memory:"), VAULT)?;
        mac.enqueue(GAME, Update::Title("A".into()))?;
        let mut reviewed = vec![];
        for title in ["B", "C"] {
            let mut peer = Journal::open(Path::new(":memory:"), VAULT)?;
            peer.enqueue(GAME, Update::Title(title.into()))?;
            peer.flush(|key, b| {
                mac.pull([key], |_| Ok(b.to_vec()))?;
                Ok(b.to_vec())
            })?;
            let value = Update::Title("Merged".into());
            assert!(mac.enqueue(GAME, value.clone()).is_err());
            assert!(mac.resolve(GAME, value, &reviewed).is_err());
            reviewed = mac.heads(GAME)?.into_iter().map(|(id, _)| id).collect();
        }
        assert_eq!(reviewed.len(), 3);
        mac.resolve(GAME, Update::Title("Merged".into()), &reviewed)?;
        assert_eq!(mac.heads(GAME)?.len(), 1);
        assert_eq!(mac.pending_count()?, 2);
        Ok(())
    }
}
