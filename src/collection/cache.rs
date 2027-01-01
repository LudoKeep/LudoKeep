//! Disposable v1 descriptor cache for background discovery. A fresh crypt listing
//! establishes membership. Install, verification and eviction read the vault directly.
use super::*;
use rusqlite::{Connection, OpenFlags, params};
use std::{collections::BTreeMap, sync::Arc};

fn open(path: &Path) -> Result<Connection> {
    // Restrict new files on Unix. The cache contains decrypted names and paths.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if !path.try_exists()? {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
        }
        let m = path.symlink_metadata()?;
        ensure!(
            m.is_file() && m.nlink() == 1 && m.mode() & 0o077 == 0,
            "Unsafe inventory cache"
        );
    }
    // macOS temporary directories can have a /var symlink in the parent path.
    #[cfg(unix)]
    let path = path
        .parent()
        .context("Missing cache directory")?
        .canonicalize()?
        .join(path.file_name().context("Missing cache name")?);
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch(
        "PRAGMA trusted_schema = OFF;
         CREATE TABLE IF NOT EXISTS descriptors (
            remote TEXT NOT NULL,
            digest TEXT NOT NULL,
            body BLOB NOT NULL,
            PRIMARY KEY(remote, digest)
         ) WITHOUT ROWID;",
    )?;
    Ok(db)
}

fn read(
    db: &Connection,
    remote: &str,
    id: &str,
    fetch: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<(Snapshot, usize)> {
    // Treat damaged or unavailable local storage as a miss. Never hide a remote error.
    if let Ok(bytes) = db.query_row(
        "SELECT body FROM descriptors WHERE remote=?1 AND digest=?2 AND length(body)<=?3",
        params![remote, id, MAX_INDEX as i64],
        |row| row.get::<_, Vec<u8>>(0),
    ) && let Ok(item) = decode_index(id, &bytes)
    {
        return Ok((item, bytes.len()));
    }
    let bytes = fetch()?;
    let item = decode_index(id, &bytes)?;
    let _ = db.execute(
        "INSERT OR REPLACE INTO descriptors(remote,digest,body) VALUES (?1,?2,?3)",
        params![remote, id, bytes],
    );
    Ok((item, bytes.len()))
}

// Disk bytes are untrusted and checked on every load. Only this process's
// immutable, validated copies are reused, and only after a fresh listing.
// Keep the latest successful listing for one profile and remote, bounded
// by descriptor count and total encoded size. No lock spans disk or network.
#[derive(Default)]
struct Index {
    profile: PathBuf,
    remote: String,
    encoded: usize,
    entries: BTreeMap<String, (Arc<Snapshot>, usize)>,
}

impl Index {
    fn new(profile: &Path, remote: &str) -> Self {
        Self {
            profile: profile.into(),
            remote: remote.into(),
            ..Default::default()
        }
    }
    fn resolve(
        &mut self,
        previous: &Self,
        id: &str,
        load: impl FnOnce() -> Result<(Snapshot, usize)>,
    ) -> Result<Snapshot> {
        let same = self.profile == previous.profile && self.remote == previous.remote;
        let hit = same.then(|| previous.entries.get(id)).flatten();
        let (item, size) = if let Some((item, size)) = hit {
            (Arc::clone(item), *size)
        } else {
            let (value, size) = load()?;
            (Arc::new(value), size)
        };
        if self.entries.len() < 4096 && self.encoded + size <= 32 * 1024 * 1024 {
            self.encoded += size;
            self.entries.insert(id.into(), (Arc::clone(&item), size));
        }
        Ok(Arc::unwrap_or_clone(item))
    }
}

static LATEST: Mutex<Option<Arc<Index>>> = Mutex::new(None);

pub(crate) fn inventory(v: &Vault, path: &Path) -> Result<Vec<Snapshot>> {
    let Ok(db) = open(path) else {
        return list(v);
    };
    let previous = LATEST
        .lock()
        .ok()
        .and_then(|cache| cache.clone())
        .unwrap_or_default();
    let mut next = Index::new(path, &v.name);
    let items = list_with(v, |id, src| {
        next.resolve(&previous, id, || {
            read(&db, &v.name, id, || get(v, src, MAX_INDEX))
        })
    })?;
    if let Ok(mut cache) = LATEST.lock() {
        *cache = Some(Arc::new(next));
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_validates_hits_and_isolates_remotes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = open(&tmp.path().join("inventory.db"))?;
        let source = tmp.path().join("sample");
        fs::write(&source, b"abc")?;
        let item = Snapshot {
            listed_id: String::new(),
            schema: 1,
            title: "Sample".into(),
            kind: Kind::Data,
            platform: String::new(),
            entry: "sample".into(),
            files: crate::collection::inventory(&source)?,
            blocks: vec![digest(&b"abc"[..])?],
            block_size: BLOCK,
        };
        let id = item.id()?;
        let fetch = || Ok(serde_json::to_vec(&item)?);
        read(&db, "A", &id, fetch)?;
        let (cached, _) = read(&db, "A", &id, || panic!("unexpected download"))?;
        assert_eq!(cached.id()?, id);
        let profile = tmp.path().join("inventory.db");
        let mut index = Index::new(&profile, "A");
        let mut visible = index.resolve(&Index::default(), &id, || read(&db, "A", &id, fetch))?;
        visible.title = "Local mutation".into();
        let mut warm = Index::new(&profile, "A");
        assert_eq!(
            warm.resolve(&index, &id, || panic!("unnecessary re-decode"))?
                .id()?,
            id
        );
        for mut other in [Index::new(&profile, "B"), Index::new(tmp.path(), "A")] {
            assert!(
                other
                    .resolve(&warm, &id, || bail!("different profile or remote"))
                    .is_err()
            );
        }
        let mut full = Index::new(&profile, "A");
        full.encoded = 32 * 1024 * 1024;
        full.resolve(&warm, &id, || panic!("warm hit"))?;
        assert!(full.entries.is_empty());
        assert!(read(&db, "B", &id, || bail!("unavailable")).is_err());
        db.execute("UPDATE descriptors SET body=x'00'", [])?;
        assert!(read(&db, "A", &id, || Ok(vec![0])).is_err());
        read(&db, "A", &id, fetch)?;
        read(&db, "A", &id, || panic!("repair was not persisted"))?;
        Ok(())
    }

    #[test]
    #[ignore = "requires disposable inventoryfixture vault"]
    fn encrypted_inventory_uses_fresh_membership() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable fixture required"
        );
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("inventory.db");
        let v = Vault {
            bin: "rclone".into(),
            name: "inventoryfixture".into(),
        };
        let source = tmp.path().join("sample");
        fs::write(&source, b"cache test fixture")?;
        let snap = Snapshot::pack(
            &source,
            "Inventory fixture".into(),
            Kind::Data,
            &source,
            &v,
            BLOCK,
            |_, _, _| Ok(()),
        )?;
        let id = snap.id()?;
        let contains =
            |items: Vec<Snapshot>| items.into_iter().any(|s| s.id().as_ref().ok() == Some(&id));
        assert!(contains(inventory(&v, &path)?));
        // A valid, locally cached descriptor absent from the listing must stay hidden.
        let mut other = snap.clone();
        other.title = "Absent fixture".into();
        let db = open(&path)?;
        read(&db, &v.name, &other.id()?, || {
            Ok(serde_json::to_vec(&other)?)
        })?;
        let warm = inventory(&v, &path)?;
        assert!(!warm.iter().any(|s| s.title == other.title));
        assert!(contains(warm));
        assert!(contains(inventory(&v, tmp.path())?));
        Ok(())
    }
}
