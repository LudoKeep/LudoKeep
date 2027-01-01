//! Immutable compressed catalog pages. One page contains the exact published
//! change bytes for one complete writer range. Its key ends with the digest
//! of the head, whose predecessor links cover the range. Each new page is
//! independent of the others and never rewrites an older page.
use super::{
    discovery::{RANGE, directory},
    *,
};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};

// Each body is bounded independently during decompression. Allow space
// for length prefixes and incompressible input in the network bound.
pub const CHECKPOINT_LIMIT: usize = (RANGE as usize) * (LIMIT + 128);

fn name(head: &Key) -> String {
    format!(
        "{}/{}.gz",
        directory(&head.device, head.sequence),
        head.digest
    )
}

pub(super) fn load(
    keys: &[Key],
    get: &mut impl FnMut(&str) -> Option<Vec<u8>>,
) -> Option<BTreeMap<String, Vec<u8>>> {
    if keys.len() != RANGE as usize {
        return None;
    }
    let bytes = get(&name(keys.last()?))?;
    if bytes.len() > CHECKPOINT_LIMIT {
        return None;
    }
    let mut input = GzDecoder::new(bytes.as_slice());
    let mut bodies = BTreeMap::new();
    for key in keys {
        let mut size = [0; 4];
        input.read_exact(&mut size).ok()?;
        let count = u32::from_le_bytes(size) as usize;
        if count == 0 || count > LIMIT {
            return None;
        }
        let mut body = vec![0; count];
        input.read_exact(&mut body).ok()?;
        if hex::encode(Sha256::digest(&body)) != key.digest {
            return None;
        }
        bodies.insert(key.path(), body);
    }
    // Require the gzip trailer and reject extra members or trailing bytes.
    if input.read(&mut [0]).ok()? != 0 || !input.into_inner().is_empty() {
        return None;
    }
    Some(bodies)
}

impl Journal {
    /// Publish at most one sealed range per call. Retain the exact local
    /// bytes until the immutable cloud copy reads back identically.
    pub fn publish_checkpoint(
        &mut self,
        expected: &str,
        mut put: impl FnMut(&str, &[u8]) -> Result<Vec<u8>>,
    ) -> Result<bool> {
        ensure!(expected == self.vault, "Incorrect checkpoint vault");
        let first: Option<(String, i64)> = self
            .db
            .query_row(
                "SELECT device,seq FROM checkpoint_parts WHERE vault=? ORDER BY device,seq LIMIT 1",
                [&self.vault],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((device, start)) = first else {
            return Ok(false);
        };
        ensure!(hex_id(&device, 32) && start > 0, "Invalid checkpoint range");
        let base = (start - 1) / RANGE * RANGE;
        let Some(end) = base.checked_add(RANGE) else {
            return Ok(false);
        };
        if start != base + 1 {
            // Upgrades can begin partway through a legacy range. Keep
            // those edits in the original journal only.
            self.forget_checkpoint(&device, end)?;
            return Ok(false);
        }
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM checkpoint_parts WHERE vault=? AND device=? AND seq=?)",
            params![self.vault, device, end],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        let mut last = None;
        {
            let mut stmt = self.db.prepare(
                "SELECT p.seq,e.digest,p.body FROM checkpoint_parts p
                 JOIN events e USING(vault,device,seq)
                 WHERE p.vault=? AND p.device=? AND p.seq BETWEEN ? AND ? AND length(p.body)<=?
                 ORDER BY p.seq",
            )?;
            let mut rows = stmt.query(params![self.vault, device, start, end, LIMIT as i64])?;
            for sequence in start..=end {
                let row = rows.next()?.context("Incomplete checkpoint")?;
                let digest: String = row.get(1)?;
                let body: Vec<u8> = row.get(2)?;
                ensure!(
                    row.get::<_, i64>(0)? == sequence
                        && hex::encode(Sha256::digest(&body)) == digest,
                    "Damaged checkpoint data"
                );
                out.write_all(&(body.len() as u32).to_le_bytes())?;
                out.write_all(&body)?;
                last = Some(digest);
            }
        }
        let key = name(&Key {
            device: device.clone(),
            sequence: end,
            digest: last.context("Empty checkpoint")?,
        });
        let bytes = out.finish()?;
        ensure!(
            bytes.len() <= CHECKPOINT_LIMIT && put(&key, &bytes)? == bytes,
            "Checkpoint readback failed"
        );
        self.forget_checkpoint(&device, end)?;
        Ok(true)
    }

    fn forget_checkpoint(&self, device: &str, end: i64) -> Result<()> {
        self.db.execute(
            "DELETE FROM checkpoint_parts WHERE vault=? AND device=? AND seq<=?",
            params![self.vault, device, end],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VAULT: &str = "11111111111111111111111111111111";
    const GAME: &str = "22222222222222222222222222222222";

    #[test]
    fn acknowledged_range_retries_and_accelerates_cold_replay() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("writer");
        let mut j = Journal::open(&path, VAULT)?;
        let edits: Vec<_> = (1..=RANGE)
            .map(|n| (GAME.to_string(), Update::Title(format!("Game {n}"))))
            .collect();
        j.enqueue_batch(&edits)?;
        assert!(!j.publish_checkpoint(VAULT, |_, _| panic!())?);
        let mut files = BTreeMap::new();
        j.flush(|key, bytes| {
            files.insert(range_path(key)?, bytes.to_vec());
            Ok(bytes.to_vec())
        })?;
        assert!(j.publish_checkpoint(GAME, |_, _| panic!()).is_err());
        let mut page = None;
        assert!(
            j.publish_checkpoint(VAULT, |key, bytes| {
                page = Some((key.to_owned(), bytes.to_vec()));
                Ok(vec![])
            })
            .is_err()
        );
        let (key, bytes) = page.unwrap();
        drop(j);
        let mut j = Journal::open(&path, VAULT)?;
        assert_eq!(j.pending_count()?, 0);
        assert!(j.publish_checkpoint(VAULT, |k, b| {
            assert_eq!(k, key);
            assert_eq!(b, bytes);
            Ok(b.to_vec())
        })?);
        assert!(!j.publish_checkpoint(VAULT, |_, _| panic!())?);
        let writer = key.split('/').next().unwrap().to_owned();
        let names = files
            .keys()
            .map(|f| f.rsplit('/').next().unwrap().to_owned())
            .collect::<Vec<_>>();
        let mut peer = Journal::open(&tmp.path().join("peer"), VAULT)?;
        let mut pages = 0;
        let report = peer.discover_with_checkpoints(
            std::slice::from_ref(&writer),
            |_| Ok(names.clone()),
            |_| panic!(),
            |k| {
                assert_eq!(k, key);
                pages += 1;
                Some(bytes.clone())
            },
        )?;
        assert_eq!(pages, 1);
        assert_eq!(report.applied, RANGE as usize);
        assert!(report.more && report.blocked.is_empty());
        assert_eq!(peer.position(&writer)?, j.position(&writer)?);
        assert_eq!(peer.heads(GAME)?, j.heads(GAME)?);
        let warm = peer.discover_with_checkpoints(
            std::slice::from_ref(&writer),
            |_| Ok(vec![]),
            |_| panic!(),
            |_| panic!(),
        )?;
        assert_eq!(warm, Discovery::default());

        // Missing history is not repaired from a checkpoint, even if
        // the checkpoint happens to contain a copy of that record.
        let mut gap = Journal::open(&tmp.path().join("gap"), VAULT)?;
        let report = gap.discover_with_checkpoints(
            std::slice::from_ref(&writer),
            |_| Ok(names[1..].to_vec()),
            |_| panic!(),
            |_| panic!(),
        )?;
        assert_eq!(report.blocked, std::slice::from_ref(&writer));
        assert!(gap.position(&writer)?.is_none());

        let mut trailing = bytes.clone();
        trailing.push(0);
        let mut wrong = GzEncoder::new(Vec::new(), Compression::fast());
        wrong.write_all(&(LIMIT as u32 + 1).to_le_bytes())?;
        for (n, bad) in [
            None,
            Some(bytes[..bytes.len() - 1].to_vec()),
            Some(trailing),
            Some(wrong.finish()?),
        ]
        .into_iter()
        .enumerate()
        {
            let mut other = Journal::open(&tmp.path().join(format!("peer-{n}")), VAULT)?;
            let mut reads = 0;
            let report = other.discover_with_checkpoints(
                std::slice::from_ref(&writer),
                |_| Ok(names.clone()),
                |p| {
                    reads += 1;
                    Ok(files[p].clone())
                },
                |_| bad.clone(),
            )?;
            assert_eq!(reads, RANGE);
            assert!(report.blocked.is_empty());
            assert_eq!(other.heads(GAME)?, peer.heads(GAME)?);
        }
        Ok(())
    }
}
