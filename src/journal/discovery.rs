//! Bounded discovery of immutable changes. Ranges are an address convention,
//! independent of transport. No mutable provider-side cursor is required.
use super::{Journal, Key, hex_id, known};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub(super) const RANGE: i64 = 128;

pub(super) fn directory(device: &str, sequence: i64) -> String {
    format!("{device}/{:019}", (sequence - 1) / RANGE)
}

/// Translate an encoded change key to its physical path relative to changes/.
pub fn range_path(key: &str) -> Result<String> {
    let k = Key::parse(key)?;
    let (_, name) = key.split_once('/').context("Invalid change key")?;
    Ok(format!("{}/{name}", directory(&k.device, k.sequence)))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub applied: usize,
    /// Writers that must be retried. No missing listing ever deletes state.
    pub blocked: Vec<String>,
    /// Continue at the next range or retry after a potential dependency arrived.
    pub more: bool,
}

impl Journal {
    /// Inspect just the next needed range for each writer. `list` returns
    /// filenames in that directory, including an empty list for an absent
    /// range. The transport must bound response sizes before buffering.
    pub fn discover(
        &mut self,
        writers: &[String],
        list: impl FnMut(&str) -> Result<Vec<String>>,
        fetch: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<Discovery> {
        self.discover_with_checkpoints(writers, list, fetch, |_| None)
    }

    /// A checkpoint is an optional accelerator, never proof of membership.
    /// Probe only for a complete range with new edits. The same replay
    /// code validates every body regardless of where it was loaded from.
    pub fn discover_with_checkpoints(
        &mut self,
        writers: &[String],
        mut list: impl FnMut(&str) -> Result<Vec<String>>,
        mut fetch: impl FnMut(&str) -> Result<Vec<u8>>,
        mut checkpoint: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Discovery> {
        ensure!(writers.iter().all(|w| hex_id(w, 32)), "Invalid writer ID");
        let mut result = Discovery::default();
        for writer in writers.iter().collect::<BTreeSet<_>>() {
            let position = self.position(writer)?.map_or(0, |(seq, _)| seq);
            let Some(next) = position.checked_add(1) else {
                continue;
            };
            let dir = directory(writer, next);
            let names = list(&dir).and_then(|files| parse_range(writer, &dir, files));
            let Ok(keys) = names else {
                result.blocked.push(writer.clone());
                continue;
            };
            let mut packed = super::checkpoint::load(&keys, &mut checkpoint);
            if let Some(bodies) = &packed {
                let paths: Vec<_> = keys.iter().map(Key::path).collect();
                // Commit a whole range in one transaction when possible.
                // An outstanding cross-writer parent falls back to normal
                // prefix progress using the same validated bodies.
                if let Ok(n) =
                    self.pull(paths.iter().map(String::as_str), |p| Ok(bodies[p].clone()))
                {
                    result.applied += n;
                    result.more |= n > 0;
                    continue;
                }
            }
            // Check known entries even on a warm refresh. A different digest
            // at an already accepted position is a fork, never a new revision.
            let mut stop = false;
            let mut last = position;
            for k in keys {
                if k.sequence <= position {
                    if !known(&self.db, &self.vault, &k).unwrap_or(false) {
                        stop = true;
                        break;
                    }
                    continue;
                }
                if last.checked_add(1) != Some(k.sequence) {
                    stop = true;
                    break;
                }
                // A single-record commit keeps a valid prefix durable if the
                // next body is corrupt, unavailable, or awaits another writer.
                // This also breaks cycles of interleaved writer dependencies.
                let path = k.path();
                match self.pull([path.as_str()], |key| {
                    if let Some(bytes) = packed.as_mut().and_then(|pack| pack.remove(key)) {
                        return Ok(bytes);
                    }
                    fetch(&range_path(key)?)
                }) {
                    Ok(n) => result.applied += n,
                    Err(_) => {
                        stop = true;
                        break;
                    }
                }
                last = k.sequence;
            }
            if stop {
                result.blocked.push(writer.clone());
            } else if last > position && last % RANGE == 0 {
                result.more = true;
            }
        }
        // Do not busy-loop on permanent gaps or forks. A later scheduled
        // refresh still retries the writer at its first uncommitted sequence.
        result.more |= result.applied > 0 && !result.blocked.is_empty();
        Ok(result)
    }
}

fn parse_range(writer: &str, dir: &str, files: Vec<String>) -> Result<Vec<Key>> {
    ensure!(files.len() <= 2 * RANGE as usize, "Excessive range listing");
    let mut keys = Vec::with_capacity(files.len());
    for file in files {
        ensure!(file.len() == 89, "Invalid change filename");
        let k = Key::parse(&format!("{writer}/{file}"))?;
        ensure!(directory(writer, k.sequence) == dir, "Wrong range");
        keys.push(k);
    }
    keys.sort_unstable();
    keys.dedup();
    ensure!(
        keys.windows(2)
            .all(|pair| pair[0].sequence != pair[1].sequence),
        "Device history fork"
    );
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Change, Update};
    use std::{collections::BTreeMap, path::Path};

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const VAULT: &str = "11111111111111111111111111111111";
    const GAME: &str = "22222222222222222222222222222222";

    #[derive(Default)]
    struct Cloud(BTreeMap<String, Vec<u8>>);

    impl Cloud {
        fn add(
            &mut self,
            device: &str,
            sequence: i64,
            previous: Option<String>,
            parents: Vec<String>,
            title: &str,
        ) -> Result<String> {
            let (key, body) = Change {
                schema: 1,
                vault: VAULT.into(),
                device: device.into(),
                sequence,
                previous,
                game: GAME.into(),
                parents,
                update: Update::Title(title.into()),
            }
            .encode()?;
            self.0.insert(range_path(&key)?, body);
            Ok(Key::parse(&key)?.digest)
        }
        fn names(&self, dir: &str) -> Vec<String> {
            self.0
                .keys()
                .rev()
                .filter_map(|k| {
                    let (prefix, name) = k.rsplit_once('/')?;
                    (prefix == dir).then(|| name.to_owned())
                })
                .collect()
        }
    }

    #[test]
    fn resume_across_range_boundary_without_history_reads() -> Result<()> {
        let mut cloud = Cloud::default();
        let mut prev = None;
        for sequence in 1..=RANGE + 1 {
            prev = Some(cloud.add(
                A,
                sequence,
                prev.clone(),
                prev.into_iter().collect(),
                "Game",
            )?);
        }
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("replay.db");
        let mut dirs = vec![];
        let mut reads = 0;
        for (expected, more) in [(128, true), (1, false), (0, false)] {
            let mut journal = Journal::open(&file, VAULT)?;
            let result = journal.discover(
                &[A.into(), A.into()],
                |dir| {
                    dirs.push(dir.to_owned());
                    let mut files = cloud.names(dir);
                    files.push(files[0].clone());
                    Ok(files)
                },
                |path| {
                    reads += 1;
                    Ok(cloud.0[path].clone())
                },
            )?;
            assert_eq!(
                result,
                Discovery {
                    applied: expected,
                    blocked: vec![],
                    more
                }
            );
        }
        assert_eq!(reads, 129);
        assert_eq!(
            dirs,
            [
                format!("{A}/0000000000000000000"),
                format!("{A}/0000000000000000001"),
                format!("{A}/0000000000000000001")
            ]
        );
        Ok(())
    }

    #[test]
    fn missed_change_preserves_prefix_and_other_writer_advances() -> Result<()> {
        let mut cloud = Cloud::default();
        let first = cloud.add(A, 1, None, vec![], "Original")?;
        let middle = cloud.add(A, 2, Some(first.clone()), vec![first], "Middle")?;
        let last = cloud.add(A, 3, Some(middle.clone()), vec![middle.clone()], "Last")?;
        cloud.add(B, 1, None, vec![], "Other")?;
        let mut j = Journal::open(Path::new(":memory:"), VAULT)?;
        let writers = [A.into(), B.into()];
        let result = j.discover(
            &writers,
            |dir| {
                Ok(cloud
                    .names(dir)
                    .into_iter()
                    .filter(|n| !n.contains(&middle))
                    .collect())
            },
            |p| {
                assert!(!p.contains(&last));
                Ok(cloud.0[p].clone())
            },
        )?;
        assert_eq!(result.applied, 2);
        assert_eq!(result.blocked, [A]);
        assert_eq!(j.position(A)?.unwrap().0, 1);
        assert_eq!(j.position(B)?.unwrap().0, 1);
        let stalled = j.discover(
            &writers,
            |d| Ok(cloud.names(d)),
            |_| anyhow::bail!("offline"),
        )?;
        assert_eq!(stalled.blocked, [A]);
        assert!(!stalled.more);
        let retry = j.discover(&writers, |d| Ok(cloud.names(d)), |p| Ok(cloud.0[p].clone()))?;
        assert_eq!(retry.applied, 2);
        assert_eq!(j.position(A)?, Some((3, last)));
        Ok(())
    }

    #[test]
    fn interleaved_writer_dependencies_eventually_resolve() -> Result<()> {
        let mut cloud = Cloud::default();
        let first = cloud.add(A, 1, None, vec![], "Base")?;
        let other = cloud.add(B, 1, None, vec![first.clone()], "Other")?;
        let last = cloud.add(A, 2, Some(first), vec![other], "Final")?;
        let mut j = Journal::open(Path::new(":memory:"), VAULT)?;
        for expected in [2, 1] {
            let result = j.discover(
                &[A.into(), B.into()],
                |d| Ok(cloud.names(d)),
                |p| Ok(cloud.0[p].clone()),
            )?;
            assert_eq!(result.applied, expected);
            assert_eq!(result.more, expected == 2);
        }
        assert_eq!(j.heads(GAME)?, [(last, Update::Title("Final".into()))]);
        Ok(())
    }

    #[test]
    fn rejects_malformed_paths_wrong_ranges_and_forks_before_fetch() -> Result<()> {
        let mut j = Journal::open(Path::new(":memory:"), VAULT)?;
        assert!(
            j.discover(&["../".into()], |_| panic!(), |_| panic!())
                .is_err()
        );
        let mut cloud = Cloud::default();
        cloud.add(A, 1, None, vec![], "One")?;
        cloud.add(A, 1, None, vec![], "Fork")?;
        let outside = format!("{:019}-{}.json", RANGE + 1, "0".repeat(64));
        for files in [
            vec!["../".into()],
            vec![outside],
            cloud.names(&directory(A, 1)),
        ] {
            let result = j.discover(&[A.into()], |_| Ok(files.clone()), |_| panic!())?;
            assert_eq!(result.blocked, [A]);
            assert!(!result.more);
        }
        assert_eq!(j.position(A)?, None);
        Ok(())
    }
}
