// Local acceleration only. A receipt never replaces a live descriptor, vault
// identity, membership check or inspection of the current installation.
use super::*;
use recovery::now;
use std::collections::BTreeMap;

const WEEK: u64 = 7 * 86400;
type Stamps = BTreeMap<String, String>;

#[derive(Serialize, Deserialize)]
struct Proof {
    remote: String,
    vault: String,
    id: String,
    checked: u64,
    cloud: String,
    local: Stamps,
}
fn path(home: &Path, v: &Vault, id: &str) -> Result<PathBuf> {
    ensure!(hash(id), "Invalid backup ID");
    Ok(home
        .join("Integrity-v1")
        .join(digest(v.name.as_bytes())?)
        .join(id))
}
fn write<T: Serialize>(p: &Path, value: &T) -> Result<()> {
    let dir = p.parent().context("Missing receipt directory")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let bytes = serde_json::to_vec(value)?;
    tmp.write_all(digest(&bytes[..])?.as_bytes())?;
    tmp.write_all(&bytes)?;
    tmp.persist(p)?;
    Ok(())
}
fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    let m = p.symlink_metadata().ok()?;
    if !m.is_file() || m.len() > 128 * 1024 * 1024 {
        return None;
    }
    let raw = fs::read(p).ok()?;
    let (checksum, body) = raw.split_at_checked(64)?;
    (digest(body).ok()?.as_bytes() == checksum)
        .then(|| serde_json::from_slice(body).ok())
        .flatten()
}
fn load(home: &Path, v: &Vault, id: &str, vault: &str) -> Option<Proof> {
    let proof: Proof = read(&path(home, v, id).ok()?)?;
    (proof.remote == v.name
        && proof.id == id
        && !vault.is_empty()
        && proof.vault == vault
        && now().checked_sub(proof.checked)? < WEEK)
        .then_some(proof)
}

// Record only regular files. Layout, links and executable bits are always
// compared to the descriptor. Platforms without Unix change times rehash.
pub(crate) fn stamps(source: &Path) -> Result<Stamps> {
    let files = inventory(source)?;
    stamp_files(source, &files)
}
fn stamp_files(source: &Path, files: &[FileInfo]) -> Result<Stamps> {
    let mut result = Stamps::new();
    let parent = source.parent().context("Missing game location")?;
    for f in files.iter().filter(|f| !f.dir && f.link.is_none()) {
        let m = parent.join(&f.path).symlink_metadata()?;
        ensure!(
            m.is_file() && m.len() == f.size,
            "Local file changed during check"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let stamp = (
                m.dev(),
                m.ino(),
                m.len(),
                m.ctime(),
                m.ctime_nsec(),
                m.mtime(),
                m.mtime_nsec(),
            );
            result.insert(
                f.path.clone(),
                digest(serde_json::to_vec(&stamp)?.as_slice())?,
            );
        }
        #[cfg(not(unix))]
        result.insert(f.path.clone(), format!("{:?}", m.modified()?));
    }
    Ok(result)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Object {
    name: String,
    size: u64,
    mod_time: String,
    #[serde(rename = "ID", default)]
    id: Option<String>,
}
fn cloud(v: &Vault, s: &Snapshot) -> Result<String> {
    let root = format!("{}/collection/blocks", v.root()?);
    let listing = v.run(&["lsjson", "--files-only", "--no-mimetype", &root])?;
    let keys: BTreeSet<_> = s.blocks.iter().collect();
    let mut found = BTreeMap::new();
    for obj in serde_json::from_str::<Vec<Object>>(&listing)? {
        if keys.contains(&obj.name) {
            ensure!(
                obj.size > 0
                    && chrono::DateTime::parse_from_rfc3339(&obj.mod_time)?.timestamp() > 0,
                "Unknown cloud block metadata"
            );
            ensure!(
                found.insert(obj.name.clone(), obj).is_none(),
                "Ambiguous cloud block"
            );
        }
    }
    ensure!(
        keys.len() == found.len(),
        "Cloud backup incomplete. Back up again before uninstalling."
    );
    digest(serde_json::to_vec(&found)?.as_slice())
}

fn save(
    home: &Path,
    v: &Vault,
    s: &Snapshot,
    vault: &str,
    checked: u64,
    cloud: String,
    local: Stamps,
) -> Result<()> {
    let id = s.id()?;
    let p = path(home, v, &id)?;
    write(
        &p,
        &Proof {
            remote: v.name.clone(),
            vault: vault.into(),
            id,
            checked,
            cloud,
            local,
        },
    )
}

// Called only after an upload or a fresh installation read back every block and verified
// the local source. A cache failure must never turn a good upload into a retry.
pub(crate) fn record_readback(
    home: &Path,
    v: &Vault,
    s: &Snapshot,
    source: &Path,
    before: Option<Stamps>,
) {
    if matches!(s.kind, Kind::Profile(_)) {
        return;
    }
    let _ = (|| -> Result<()> {
        let checked = now();
        let size = s.size();
        crate::traffic::progress("Checking vault and cloud blocks", size, size);
        // All three checks are independent after the snapshot was read back.
        let (vault, blocks, local) = std::thread::scope(|scope| -> Result<_> {
            let identity = scope.spawn(|| sync_stage::identity(v));
            let listing = scope.spawn(|| cloud(v, s));
            let local = before
                .filter(|b| stamps(source).as_ref().ok() == Some(b))
                .unwrap_or_default();
            let vault = identity.join().ok().context("Vault check interrupted")??;
            let blocks = listing.join().ok().context("Cloud listing interrupted")??;
            Ok((vault, blocks, local))
        })?;
        if let Some(vault) = vault {
            crate::traffic::progress("Saving verification receipt", size, size);
            save(home, v, s, &vault, checked, blocks, local)?;
        }
        Ok(())
    })();
}
pub(crate) fn verify(home: &Path, v: &Vault, s: &Snapshot) -> Result<()> {
    if matches!(s.kind, Kind::Profile(_)) {
        return s.verify_remote(v);
    }
    let Some(vault) = sync_stage::identity(v)? else {
        return s.verify_remote(v);
    };
    readback(home, v, s, &vault, false)?;
    Ok(())
}

fn checked_source(s: &Snapshot, source: &Path, previous: &Stamps) -> Result<Stamps> {
    ensure!(
        inventory(source)? == s.files,
        "Local files differ from backup. Nothing removed."
    );
    let current = stamp_files(source, &s.files)?;
    let dir = source.parent().context("Missing parent")?;
    if previous.is_empty() {
        s.verify_source(source)?;
    } else {
        for (key, ranges) in s.blocks.iter().zip(s.ranges()) {
            if ranges
                .iter()
                .any(|(f, _, _)| !cfg!(unix) || current.get(&f.path) != previous.get(&f.path))
            {
                ensure!(
                    matches_block(dir, &ranges, key)?,
                    "Local files differ from backup. Nothing removed."
                );
            }
        }
    }
    ensure!(
        inventory(source)? == s.files && stamp_files(source, &s.files)? == current,
        "Files changed during verification"
    );
    Ok(current)
}

// Caller has just fetched the descriptor by digest and checked the vault.
pub(crate) fn check(
    home: &Path,
    v: &Vault,
    s: &Snapshot,
    vault: Option<&str>,
    source: &Path,
) -> Result<bool> {
    let id = s.id()?;
    let proof = vault.and_then(|key| load(home, v, &id, key));
    traffic::progress("Checking cloud availability", 0, 0);
    let fast = if let Some(ref r) = proof {
        cloud(v, s)? == r.cloud
    } else {
        false
    };
    if !fast {
        traffic::progress("Reading back cloud backup", 0, 0);
        if let Some(key) = vault {
            readback(home, v, s, key, false)?;
        } else {
            verify(home, v, s)?;
        }
    }
    traffic::progress("Checking local changes", 0, 0);
    let local = checked_source(
        s,
        source,
        &proof.filter(|_| fast).map(|r| r.local).unwrap_or_default(),
    )?;
    if let Some(mut r) = vault.and_then(|key| load(home, v, &id, key)) {
        r.local = local;
        let _ = write(&path(home, v, &id)?, &r);
    }
    Ok(fast)
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    vault: String,
    id: String,
    started: u64,
    cloud: String,
    // Prefix from older sequential checks, in descriptor order.
    next: usize,
    #[serde(default)]
    done: BTreeSet<String>,
}

impl Cursor {
    fn matches(&self, vault: &str, id: &str, inventory: &str, count: usize) -> bool {
        self.id == id
            && self.vault == vault
            && self.cloud == inventory
            && now()
                .checked_sub(self.started)
                .is_some_and(|age| age < WEEK)
            && self.next <= count
    }
}

const VERIFY_WORKERS: usize = 4;

// Join the whole batch even on error. Keep successful siblings when one
// download fails, without recording any block before its digest is checked.
fn download_batch(
    keys: &[&String],
    fetch: impl Fn(&str) -> Result<()> + Sync,
    mut record: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for &key in keys {
            let tx = tx.clone();
            let fetch = &fetch;
            scope.spawn(move || {
                let _ = tx.send((key, fetch(key)));
            });
        }
        drop(tx);
        let mut failure = None;
        for (key, result) in rx {
            if let Err(e) = result.and_then(|()| record(key)) {
                failure.get_or_insert(e);
            }
        }
        failure.map_or(Ok(()), Err)
    })
}

fn readback(home: &Path, v: &Vault, s: &Snapshot, vault: &str, background: bool) -> Result<bool> {
    let id = s.id()?;
    let file = path(home, v, &id)?;
    let cursor = file.with_extension("progress");
    fs::create_dir_all(file.parent().unwrap())?;
    // A manual check may start while the idle worker finishes its batch.
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file.with_extension("lock"))?;
    guard.lock()?;
    sync_stage::require_identity(v, vault)?;
    s.verify_descriptor(v)?;
    let old = read::<Proof>(&file).filter(|r| r.id == id && r.remote == v.name && r.vault == vault);
    if !background && file.exists() {
        fs::remove_file(&file)?;
    }
    let inventory = cloud(v, s)?;
    let mut run = read::<Cursor>(&cursor)
        .filter(|c| c.matches(vault, &id, &inventory, s.blocks.len()))
        .unwrap_or_else(|| Cursor {
            vault: vault.into(),
            id,
            started: now(),
            cloud: inventory,
            next: 0,
            done: BTreeSet::new(),
        });
    run.done.extend(s.blocks[..run.next].iter().cloned());
    let unique = s.blocks.iter().collect::<BTreeSet<_>>();
    let total = unique.len() as u64;
    run.done.retain(|k| unique.contains(k));
    let missing = unique
        .into_iter()
        .filter(|k| !run.done.contains(*k))
        .collect::<Vec<_>>();
    let root = format!("{}/collection", v.root()?);
    let reused = run.done.len() as u64;
    let report = |count: usize| {
        traffic::progress_with_reuse("Reading back cloud backup", count as u64, total, reused)
    };
    report(run.done.len());
    for batch in missing.chunks(VERIFY_WORKERS) {
        download_batch(
            batch,
            |key| read_block(v, &root, key, s.block_size, &mut std::io::sink()),
            |key| {
                run.done.insert(key.to_owned());
                write(&cursor, &run)?;
                report(run.done.len());
                Ok(())
            },
        )?;
        if background && run.done.len() < total as usize {
            return Ok(false);
        }
    }
    ensure!(
        run.done.len() == total as usize,
        "Incomplete backup verification"
    );
    sync_stage::require_identity(v, vault)?;
    s.verify_descriptor(v)?;
    if !run.matches(vault, &s.id()?, &cloud(v, s)?, s.blocks.len()) {
        let _ = fs::remove_file(&cursor);
        bail!("Cloud blocks changed during the integrity check");
    }
    save(
        home,
        v,
        s,
        vault,
        run.started,
        run.cloud,
        old.map(|r| r.local).unwrap_or_default(),
    )?;
    let _ = fs::remove_file(cursor);
    Ok(true)
}
fn advance(home: &Path, v: &Vault, vault: &str, id: &str) -> Result<bool> {
    let s = recovery::snapshot(v, &v.root()?, id)?;
    ensure!(s.primary(), "Unexpected game data");
    readback(home, v, &s, vault, true)
}

#[derive(Default)]
pub(crate) struct Maintenance {
    next: u64,
    last: Option<String>,
    worker: Option<mpsc::Receiver<(Option<String>, Result<()>)>>,
    issue_id: Option<String>,
    pub(crate) issue: Option<String>,
}
impl Maintenance {
    pub(crate) fn running(&self) -> bool {
        self.worker.is_some()
    }
}
impl App {
    pub(crate) fn integrity_tick(&mut self, ctx: &Context) {
        if let Some(rx) = &self.integrity.worker {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return;
                }
                Ok((last, Ok(()))) => {
                    if self.integrity.issue_id == last || last.is_none() {
                        if self.integrity.issue.as_ref() == Some(&self.notice) {
                            self.notice.clear();
                        }
                        self.integrity.issue = None;
                        self.integrity.issue_id = None;
                    }
                    self.integrity.last = last;
                }
                outcome => {
                    let (last, error) = outcome
                        .unwrap_or_else(|_| (None, Err(anyhow::anyhow!("Check interrupted"))));
                    self.integrity.last = last;
                    let e = error.unwrap_err();
                    let msg = format!("Background backup check paused. {e:#}");
                    self.integrity.issue_id = self.integrity.last.clone();
                    self.integrity.issue = Some(msg.clone());
                    if self.notice.is_empty() {
                        self.notice = msg
                    }
                    self.integrity.next = now() + 3600;
                }
            }
            self.integrity.worker = None;
        }
        let Some(vault) = self.live.vault.clone() else {
            return;
        };
        if self.db.pause_integrity || !self.listed || self.db.remote.is_empty() {
            return;
        }
        if self.integrity.next == 0 || ctx.input(|i| !i.events.is_empty()) {
            self.integrity.next = now() + 120;
        }
        ctx.request_repaint_after(Duration::from_secs(30));
        if now() < self.integrity.next
            || self.pending.is_some()
            || self.cloud.engaged()
            || self.importing()
            || self.review_open()
            || self.edit.is_some()
            || self.manager.is_some()
            || self.restore.is_some()
            || self.cloud.dialog.is_some()
            || self.live.requires_attention()
        {
            return;
        }
        self.integrity.next = now() + 30;
        let home = self.path.parent().unwrap().to_owned();
        let v = self.db.vault();
        let ids = self
            .db
            .games
            .iter()
            .enumerate()
            .filter(|(i, g)| self.visible_in_library(*i) && g.primary_path().exists())
            .filter_map(|(_, g)| self.primary_receipt(g))
            .filter(|id| hash(id))
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            return;
        }
        // Continue with other games even when a particular backup is unhealthy.
        let mut order: Vec<_> = ids.into_iter().collect();
        if let Some(prev) = &self.integrity.last {
            let index = order.partition_point(|id| id <= prev);
            order.rotate_left(index);
        }
        let (tx, rx) = mpsc::channel();
        self.integrity.worker = Some(rx);
        std::thread::spawn(move || {
            let mut last = None;
            let result = (|| -> Result<()> {
                for id in order {
                    if load(&home, &v, &id, &vault)
                        .is_some_and(|p| now().saturating_sub(p.checked) < WEEK - 86400)
                    {
                        continue;
                    }
                    last = Some(id.clone());
                    if let Err(e) = advance(&home, &v, &vault, &id) {
                        let _ = fs::remove_file(path(&home, &v, &id)?);
                        return Err(e);
                    }
                    break;
                }
                Ok(())
            })();
            let _ = tx.send((last, result));
        });
    }
    pub(crate) fn primary_receipt(&self, g: &Game) -> Option<String> {
        let p = g.primary_path();
        recovery::managed_id(self.path.parent()?, p)
            .map(str::to_owned)
            .or_else(|| self.db.primary_link(g).map(|r| r.id.clone()))
    }
    pub(crate) fn recent_backup(&self, g: &Game) -> bool {
        let Some(vault) = &self.live.vault else {
            return false;
        };
        self.primary_receipt(g)
            .and_then(|id| load(self.path.parent()?, &self.db.vault(), &id, vault))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parallel_failure_preserves_other_successes() {
        let keys = ["a", "b", "c", "d"].map(str::to_owned);
        let barrier = std::sync::Barrier::new(VERIFY_WORKERS);
        let mut done = BTreeSet::new();
        let result = download_batch(
            &keys.iter().collect::<Vec<_>>(),
            |k| {
                barrier.wait();
                ensure!(k != "b", "interrupted");
                Ok(())
            },
            |k| {
                done.insert(k.to_owned());
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(done, BTreeSet::from(["a", "c", "d"].map(str::to_owned)));
    }
    #[test]
    fn cursor_requires_unchanged_inventory_identity_and_age() {
        let mut c = Cursor {
            id: "i".into(),
            vault: "v".into(),
            cloud: "c".into(),
            started: now(),
            next: 1,
            done: BTreeSet::new(),
        };
        assert!(c.matches("v", "i", "c", 3));
        assert!(!c.matches("v", "i", "changed", 3));
        assert!(!c.matches("v", "other", "c", 3));
        assert!(!c.matches("other", "i", "c", 3));
        assert!(!c.matches("v", "i", "c", 0));
        c.started -= WEEK;
        assert!(!c.matches("v", "i", "c", 3));
    }
    #[test]
    #[ignore = "Requires isolated integrityfixture"]
    fn integrity_receipt_and_background_readback() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated fixtures"
        );
        let t = tempfile::tempdir()?;
        let home = t.path().join("profile");
        fs::create_dir(&home)?;
        let source = t.path().join("Disc.iso");
        fs::write(&source, b"abcdefghijklmnopqrstuvwxabcd")?;
        let v = Vault {
            bin: "rclone".into(),
            name: "integrityfixture".into(),
        };
        let vault = "8".repeat(32);
        sync_stage::bootstrap_fixture(&v, &vault)?;
        let before = stamps(&source)?;
        let mut phases = vec![];
        let s = Snapshot::pack(
            &source,
            "Disc".into(),
            Kind::Data,
            &source,
            &v,
            4,
            |phase, _, _| {
                phases.push(phase);
                Ok(())
            },
        )?;
        assert!(phases.ends_with(&["Uploading backup index", "Verifying backup index"]));
        let id = s.id()?;
        record_readback(&home, &v, &s, &source, Some(before));
        let file = path(&home, &v, &id)?;
        let mut proof = load(&home, &v, &id, &vault).context("No verified backup receipt")?;
        assert!(!proof.local.is_empty());
        assert!(load(&home, &v, &id, "other").is_none());
        let fast = || check(&home, &v, &s, Some(&vault), &source);
        assert!(fast()?);
        fs::write(&source, b"abcdZZZZijklmnopqrstuvwxabcd")?;
        assert!(fast().is_err());
        fs::write(&source, b"abcdefghijklmnopqrstuvwxabcd")?;
        assert!(fast()?);
        proof.checked = now() - WEEK;
        write(&file, &proof)?;
        assert!(!fast()?);
        assert!(fast()?);
        fs::write(&file, b"broken")?;
        assert!(!fast()?);
        fs::remove_file(&file)?;
        let cursor = file.with_extension("progress");
        write(
            &cursor,
            &Cursor {
                vault: vault.clone(),
                id: id.clone(),
                started: now(),
                cloud: cloud(&v, &s)?,
                next: 1,
                done: BTreeSet::new(),
            },
        )?;
        assert!(!fast()?);
        assert!(!cursor.exists());
        assert!(fast()?);
        fs::remove_file(&file)?;
        assert!(!advance(&home, &v, &vault, &id)?);
        assert!(!file.exists());
        let partial = read::<Cursor>(&cursor).unwrap();
        assert_eq!(partial.done.len(), VERIFY_WORKERS);
        // A second idle pass would need another batch if it lost the first.
        assert!(advance(&home, &v, &vault, &id)?);
        assert!(!cursor.exists());
        assert!(fast()?);
        s.install_tracked(&home, &v, Some(&home))?;
        assert_eq!(fs::read(s.path(&home)?)?, b"abcdefghijklmnopqrstuvwxabcd");
        fs::remove_file(&file)?;
        assert!(!advance(&home, &v, &vault, &id)?);
        let key = read::<Cursor>(&cursor).unwrap().done.pop_first().unwrap();
        let block = format!("{}/collection/blocks/{}", v.root()?, key);
        v.run(&["deletefile", &block])?;
        assert!(fast().is_err());
        assert!(source.exists());
        put(&v, &block, b"junk")?;
        assert!(fast().is_err());
        assert!(source.exists());
        Ok(())
    }
}
