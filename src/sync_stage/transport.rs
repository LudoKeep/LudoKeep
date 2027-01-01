use super::*;
use ludokeep::journal::{CHECKPOINT_LIMIT, Change, Discovery, LIMIT, range_path};
use std::collections::{BTreeMap, BTreeSet};

// Bound responses before buffering. A missing directory is an empty
// range on providers that do not materialize empty folders.
fn listing(v: &Vault, option: &str, path: &str) -> Result<String> {
    use std::{io::Read, process::Stdio};
    let mut child = v
        .cmd()
        .args(["lsf", option, path])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut buf = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut buf);
    if read.is_err() || buf.len() > LIMIT {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(buf.len() <= LIMIT, "Oversized v2 directory listing");
    if status.code() == Some(3) && buf.is_empty() {
        return Ok(String::new());
    }
    ensure!(status.success(), "Could not list the v2 library");
    Ok(String::from_utf8(buf)?)
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

// Drive can contain multiple files with the same name. Never silently
// collapse them into one identity, writer directory or change record.
fn unique(names: &str) -> Result<BTreeSet<&str>> {
    let mut values = BTreeSet::new();
    for name in names.lines() {
        ensure!(
            !name.is_empty() && values.insert(name),
            "Duplicate or empty entry in the v2 library"
        );
    }
    Ok(values)
}

fn root(v: &Vault) -> Result<String> {
    v.root()?; // requires a configured crypt remote
    Ok(format!("{}:LudoKeep/v2", v.name))
}

// Immutable identity, distinct from the change history. A missing identity
// never authorizes an upload, even if the configured alias is unchanged.
pub(crate) fn identity(v: &Vault) -> Result<Option<String>> {
    let base = root(v)?;
    let names = listing(v, "--files-only", &base)?;
    if !unique(&names)?.contains("identity") {
        return Ok(None);
    }
    let id = String::from_utf8(collection::get(v, &format!("{base}/identity"), 32)?)?;
    ensure!(valid_id(&id), "Invalid vault identity");
    Ok(Some(id))
}

fn changes(v: &Vault, expected: &str) -> Result<String> {
    ensure!(
        identity(v)?.as_deref() == Some(expected),
        "Missing or changed cloud identity. Staged library is disconnected."
    );
    Ok(format!("{}:LudoKeep/v2/{expected}/changes", v.name))
}

pub(super) fn pull(v: &Vault, expected: &str, path: &Path) -> Result<Discovery> {
    let base = changes(v, expected)?;
    let writers = devices(v, &base)?;
    let mut j = Journal::open(path, expected)?;
    let checkpoints = format!("{}:LudoKeep/v2/{expected}/checkpoints", v.name);
    j.discover_with_checkpoints(
        &writers,
        |dir| {
            Ok(
                unique(&listing(v, "--files-only", &format!("{base}/{dir}"))?)?
                    .into_iter()
                    .map(String::from)
                    .collect(),
            )
        },
        |file| collection::get(v, &format!("{base}/{file}"), LIMIT),
        |key| collection::get(v, &format!("{checkpoints}/{key}"), CHECKPOINT_LIMIT).ok(),
    )
}

// Keep this accelerator separate from journal publication. A failed upload
// must never block durable edits or prevent projection of a good library.
pub(super) fn checkpoint(v: &Vault, expected: &str, j: &mut Journal) -> Result<bool> {
    j.publish_checkpoint(expected, |key, bytes| {
        require_identity(v, expected)?;
        let path = format!("{}:LudoKeep/v2/{expected}/checkpoints/{key}", v.name);
        create(v, &path, bytes)?;
        let received = collection::get(v, &path, CHECKPOINT_LIMIT)?;
        require_identity(v, expected)?;
        Ok(received)
    })
}

#[cfg(test)]
pub(super) fn flush_fixture(v: &Vault, expected: &str, j: &mut Journal) -> Result<usize> {
    ensure!(
        v.name == "migrationfixture" && std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
        "Disposable migration fixture required"
    );
    flush(v, expected, j)
}

fn devices(v: &Vault, base: &str) -> Result<Vec<String>> {
    let names = listing(v, "--dirs-only", base)?;
    unique(&names)?
        .into_iter()
        .map(|s| {
            let id = s.strip_suffix('/').context("Malformed writer folder")?;
            ensure!(valid_id(id), "Unknown v2 writer");
            Ok(id.to_owned())
        })
        .collect()
}

fn create(v: &Vault, dst: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    v.run(&[
        "copyto",
        "--immutable",
        "--ignore-existing",
        tmp.path().to_str().context("Invalid staging path")?,
        dst,
    ])?;
    Ok(())
}

// Explicit activation only. No implicit claim on a vault with a missing
// marker and existing history. Recheck after creation, since rclone cannot
// provide a portable compare-and-swap across concurrent writers.
pub(crate) fn bootstrap(v: &Vault, expected: &str) -> Result<()> {
    ensure!(valid_id(expected), "Invalid staged vault ID");
    if let Some(current) = identity(v)? {
        ensure!(current == expected, "Another v2 library is already present");
        return Ok(());
    }
    let base = root(v)?;
    ensure!(
        listing(v, "--dirs-only", &base)?.is_empty()
            && listing(v, "--files-only", &base)?.is_empty(),
        "Found unclaimed v2 data. Recover the original identity before activating."
    );
    create(v, &format!("{base}/identity"), expected.as_bytes())?;
    changes(v, expected)?;
    Ok(())
}

fn present(v: &Vault, base: &str, key: &str) -> Result<bool> {
    let (dir, file) = key.rsplit_once('/').context("Missing change range")?;
    let (seq, _) = file.split_once('-').context("Invalid change name")?;
    let names = listing(v, "--files-only", &format!("{base}/{dir}"))?;
    let files = unique(&names)?;
    ensure!(
        !files.iter().any(|s| s.starts_with(seq) && *s != file),
        "Writer history fork. Pending change retained."
    );
    Ok(files.contains(file))
}

pub(super) fn flush(v: &Vault, expected: &str, j: &mut Journal) -> Result<usize> {
    if j.pending_count()? == 0 {
        return Ok(0);
    }
    let base = changes(v, expected)?;
    j.flush(|key, bytes| {
        let change: Change = serde_json::from_slice(bytes)?;
        ensure!(
            change.vault == expected,
            "Outgoing change belongs to a different vault"
        );
        let physical = range_path(key)?;
        if let Some(previous) = change.previous {
            let predecessor = range_path(&format!(
                "{}/{:019}-{previous}.json",
                change.device,
                change.sequence - 1
            ))?;
            ensure!(
                present(v, &base, &predecessor)?,
                "Missing previous remote revision"
            );
        }
        let dst = format!("{base}/{physical}");
        if !present(v, &base, &physical)? {
            changes(v, expected)?;
            create(v, &dst, bytes)?;
        }
        let received = collection::get(v, &dst, LIMIT)?;
        ensure!(
            present(v, &base, &physical)?,
            "Published revision not visible"
        );
        changes(v, expected)?;
        // Journal removes the row only after exact byte comparison.
        Ok(received)
    })
}

// Activation audit only. Compare the entire committed history, including
// ranges below current cursors. An interrupted upload can be on both sides.
pub(super) fn audit(v: &Vault, expected: &str, path: &Path) -> Result<()> {
    let base = changes(v, expected)?;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    let mut stmt = db.prepare(
        "SELECT e.device,e.seq,e.digest,o.digest IS NOT NULL
         FROM events e LEFT JOIN outbox o
         ON e.vault=o.vault AND e.seq=o.seq AND e.digest=o.digest
         WHERE e.vault=?",
    )?;
    let mut local = BTreeMap::new();
    let mut rows = stmt.query([expected])?;
    while let Some(row) = rows.next()? {
        let device: String = row.get(0)?;
        let sequence: i64 = row.get(1)?;
        let digest: String = row.get(2)?;
        let pending: bool = row.get(3)?;
        let physical = range_path(&format!("{device}/{sequence:019}-{digest}.json"))?;
        local.insert(physical, (digest, pending));
    }
    drop(rows);
    drop(stmt);
    drop(db);
    for device in devices(v, &base)? {
        let ranges = listing(v, "--dirs-only", &format!("{base}/{device}"))?;
        for range in unique(&ranges)? {
            let bucket = range.strip_suffix('/').context("Malformed writer range")?;
            ensure!(
                bucket.len() == 19 && bucket.bytes().all(|b| b.is_ascii_digit()),
                "Unexpected writer range"
            );
            let dir = format!("{device}/{bucket}");
            let names = listing(v, "--files-only", &format!("{base}/{dir}"))?;
            for name in unique(&names)? {
                let key = format!("{dir}/{name}");
                let (digest, _) = local
                    .remove(&key)
                    .context("Unexpected cloud change. Pull all changes and check for forks.")?;
                let body = collection::get(v, &format!("{base}/{key}"), LIMIT)?;
                ensure!(vault::digest(&body[..])? == digest, "Corrupt cloud change");
            }
        }
    }
    ensure!(
        local.values().all(|(_, pending)| *pending),
        "Previously committed change missing from cloud"
    );
    changes(v, expected)?;
    Ok(())
}

pub(crate) fn require_identity(v: &Vault, id: &str) -> Result<()> {
    ensure!(
        identity(v)?.as_deref() == Some(id),
        "The library identity changed. Automatic backup paused."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_duplicate_names_are_ambiguous() {
        assert!(unique("identity\nidentity\n").is_err());
        assert!(unique("device/\ndevice/\n").is_err());
        assert!(unique("unexpected\n\n").is_err());
        assert_eq!(unique("identity\n").unwrap().len(), 1);
        assert!(!valid_id(&"../a".repeat(8)));
    }
    #[test]
    #[ignore = "requires isolated wirefixture"]
    fn bootstrap_retries_and_historical_audit() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated vaults"
        );
        let v = Vault {
            name: "wirefixture".into(),
            bin: "rclone".into(),
        };
        let id = random_id()?;
        let game = random_id()?;
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("stage.db");
        let mut j = Journal::open(&path, &id)?;
        j.enqueue(&game, Update::Favorite(true))?;
        assert!(flush(&v, &id, &mut j).is_err());
        assert_eq!(identity(&v)?, None);
        bootstrap(&v, &id)?;
        bootstrap(&v, &id)?;
        assert!(bootstrap(&v, &random_id()?).is_err());
        audit(&v, &id, &path)?;

        // Simulate an upload completed just before losing the first ACK.
        let base = changes(&v, &id)?;
        let mut remote_key = String::new();
        let interrupted = j.flush(|key, body| {
            remote_key = format!("{base}/{}", range_path(key)?);
            create(&v, &remote_key, body)?;
            anyhow::bail!("interrupted")
        });
        assert!(interrupted.is_err());
        assert_eq!(j.pending_count()?, 1);
        audit(&v, &id, &path)?;
        assert_eq!(flush(&v, &id, &mut j)?, 1);
        assert_eq!(flush(&v, &id, &mut j)?, 0);
        audit(&v, &id, &path)?;
        // Only the synthetic fixture object is removed.
        v.run(&["deletefile", &remote_key])?;
        assert!(audit(&v, &id, &path).is_err());
        j.enqueue(&game, Update::Favorite(false))?;
        assert!(flush(&v, &id, &mut j).is_err());
        let fork = format!(
            "{}-{}.json",
            remote_key.rsplit_once('-').unwrap().0,
            "f".repeat(64)
        );
        create(&v, &fork, b"fork")?;
        assert!(audit(&v, &id, &path).is_err());
        assert!(flush(&v, &id, &mut j).is_err());
        assert_eq!(j.pending_count()?, 1);

        // Populate a sealed synthetic writer range in a single encrypted
        // copy. The peer must still see every original filename and reproduce
        // the writer's heads without adopting any writer credentials.
        v.run(&["deletefile", &fork])?;
        let mut writer = Journal::open(&tmp.path().join("local.db"), &id)?;
        let batch: Vec<_> = (1..=128)
            .map(|n| (game.clone(), Update::Title(format!("Test game {n}"))))
            .collect();
        writer.enqueue_batch(&batch)?;
        let tree = tmp.path().join("changes");
        writer.flush(|key, body| {
            let file = tree.join(range_path(key)?);
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(&file, body)?;
            Ok(fs::read(file)?)
        })?;
        v.run(&["copy", "--immutable", tree.to_str().unwrap(), &base])?;
        assert!(checkpoint(&v, &random_id()?, &mut writer).is_err());
        assert!(checkpoint(&v, &id, &mut writer)?);
        assert!(!checkpoint(&v, &id, &mut writer)?);
        let fresh = tmp.path().join("peer.db");
        let report = pull(&v, &id, &fresh)?;
        assert_eq!(report.applied, 128);
        assert!(report.more && report.blocked.is_empty());
        assert_eq!(pull(&v, &id, &fresh)?, Discovery::default());
        let peer = Journal::open(&fresh, &id)?;
        assert_eq!(peer.heads(&game)?, writer.heads(&game)?);
        assert_eq!(peer.pending_count()?, 0);
        Ok(())
    }
}
