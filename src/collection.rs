//! Immutable encrypted components. A descriptor is published only after readback.
pub(crate) mod cache;
pub(crate) mod integrity;
use super::*;
use anyhow::bail;
use std::sync::{Condvar, Mutex};
use std::{
    collections::BTreeSet,
    io::{Read, Seek, SeekFrom, Write},
    process::Stdio,
};
use vault::digest;

// Limit buffers separately from network requests. Guards release their
// slot even if compression, rclone or verification fails.
struct Slots {
    free: Mutex<usize>,
    changed: Condvar,
}
struct Permit<'a>(&'a Slots);
impl Slots {
    fn new(n: usize) -> Self {
        Self {
            free: Mutex::new(n),
            changed: Condvar::new(),
        }
    }
    fn acquire(&self) -> Permit<'_> {
        let free = self.free.lock().unwrap();
        let mut free = self.changed.wait_while(free, |n| *n == 0).unwrap();
        *free -= 1;
        Permit(self)
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap() += 1;
        self.0.changed.notify_one();
    }
}
const UPLOADS: usize = 8;
const READBACKS: usize = 6;
struct Pipeline<'a> {
    vault: &'a Vault,
    root: &'a str,
    upload: Slots,
    readback: Slots,
    buffers: Slots,
}

pub(crate) const BLOCK: usize = 32 * 1024 * 1024;
const MAX_INDEX: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    Data,
    Mods,
    Mod(String),
    Art,
    Cover,
    Engine(String),
    Runtime(String),
    Launcher,
    Profile(usize),
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileInfo {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) executable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<String>,
    pub(crate) dir: bool,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    // Display lookup only. Validation always hashes the current contents.
    #[serde(skip)]
    pub(crate) listed_id: String,
    schema: u8,
    pub title: String,
    pub kind: Kind,
    pub platform: String,
    pub(crate) entry: String,
    files: Vec<FileInfo>,
    pub(crate) blocks: Vec<String>,
    block_size: usize,
}
pub(crate) fn hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn utf(path: &Path) -> Result<&str> {
    path.to_str().context("Non-UTF8 path")
}
// Only a single filename pointing to a regular sibling in a Mac app.
fn valid_link(path: &str, name: &str) -> bool {
    path.contains(".app/Contents/Frameworks/")
        && path.ends_with(".dylib")
        && name.ends_with(".dylib")
        && !name.contains(['/', char::from(92)])
        && saves::portable(name)
}
fn inspect(path: &Path, rel: String, files: &mut Vec<FileInfo>) -> Result<()> {
    ensure!(
        files.len() < 100000 && saves::portable(&rel) && rel.split('/').count() < 64,
        "Unsupported path or too many files: {rel}"
    );
    let m = path.symlink_metadata()?;
    let link = if m.is_symlink() {
        let target = fs::read_link(path)?;
        let name = utf(&target)?;
        ensure!(
            valid_link(&rel, name) && path.with_file_name(name).symlink_metadata()?.is_file(),
            "Unsupported library link: {rel}"
        );
        Some(name.to_owned())
    } else {
        None
    };
    ensure!(
        m.is_file() || m.is_dir() || link.is_some(),
        "Links and special files are unsupported: {rel}"
    );
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    files.push(FileInfo {
        path: rel.clone(),
        size: if m.is_file() { m.len() } else { 0 },
        link,
        dir: m.is_dir(),
        executable,
    });
    if m.is_dir() {
        let mut children = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let p = child.path();
            inspect(
                &p,
                format!("{rel}/{}", utf(Path::new(&child.file_name()))?),
                files,
            )?
        }
    }
    Ok(())
}
pub fn source_size(path: &Path) -> Result<u64> {
    Ok(inventory(path)?.iter().map(|f| f.size).sum())
}
pub(crate) fn inventory(source: &Path) -> Result<Vec<FileInfo>> {
    ensure!(source.is_absolute(), "Choose an absolute path");
    let name = utf(Path::new(
        source.file_name().context("Select a dedicated folder")?,
    ))?;
    let mut files = vec![];
    inspect(source, name.into(), &mut files)?;
    Ok(files)
}
pub(crate) fn listing_id(files: &[FileInfo]) -> Result<String> {
    digest(serde_json::to_vec(files)?.as_slice())
}
pub(crate) enum Approval<'a> {
    Contents(&'a str),
    Listing(&'a str),
}
pub fn fingerprint(source: &Path, entry: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let parent = source.parent().context("Invalid package")?;
    h.update(serde_json::to_vec(entry.strip_prefix(parent)?)?);
    for f in inventory(source)? {
        h.update(serde_json::to_vec(&f)?);
        if !f.dir && f.link.is_none() {
            h.update(digest(fs::File::open(parent.join(&f.path))?)?);
        }
    }
    Ok(hex::encode(h.finalize()))
}
pub(crate) enum RemovalMode<'a> {
    Permanent,
    Trash {
        vault: Option<&'a str>,
        profile: &'a Path,
    },
}
impl Snapshot {
    pub(crate) fn mac_bundle(&self) -> bool {
        self.kind == Kind::Launcher
            && !self.entry.contains('/')
            && arch::app_path(Path::new(&self.entry))
            && self.platform.starts_with("macos-")
            && self
                .files
                .first()
                .is_some_and(|f| f.dir && f.path == self.entry)
    }
    pub(crate) fn primary(&self) -> bool {
        self.kind == Kind::Data || self.mac_bundle()
    }
    pub(crate) fn contains_app(&self) -> bool {
        self.kind == Kind::Data
            && self.files.iter().any(|f| {
                f.dir && f.path.matches('/').count() == 1 && arch::app_path(Path::new(&f.path))
            })
    }
    pub(crate) fn files(&self) -> &[FileInfo] {
        &self.files
    }
    pub(crate) fn source_matches(&self, source: &Path, entry: &Path) -> Result<bool> {
        self.validate()?;
        let parent = source.parent().context("Missing parent")?;
        Ok(parent.join(&self.entry) == entry
            && inventory(source)? == self.files
            && self.verify_local(parent)?)
    }
    pub fn size(&self) -> u64 {
        self.files
            .iter()
            .fold(0u64, |n, f| n.saturating_add(f.size))
    }
    pub fn id(&self) -> Result<String> {
        digest(serde_json::to_vec(self)?.as_slice())
    }
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.schema, 1 | 2)
                && self.title.len() <= 512
                && !self.title.trim().is_empty()
                && self.files.len() <= 100000
                && self.block_size > 0
                && self.block_size <= BLOCK,
            "Invalid component metadata"
        );
        let root = &self.files.first().context("Empty component")?.path;
        ensure!(
            !root.contains('/') && self.files.iter().any(|f| f.path == self.entry),
            "Missing package root or entry"
        );
        if self.kind == Kind::Data && crate::engines::disc(Path::new(root)) {
            ensure!(
                self.entry == *root
                    && self.files.len() == 1
                    && !self.files[0].dir
                    && self.files[0].link.is_none()
                    && self.files[0].size > 0,
                "Invalid disc image snapshot"
            );
        }
        if let Kind::Mod(name) = &self.kind {
            ludokeep::journal::Asset::Mod(name.clone()).validate()?;
        }
        if self.kind.is_mod() {
            ensure!(
                self.entry == *root
                    && self.files[0].dir
                    && self.files.iter().all(|f| f.link.is_none()),
                "Invalid mod folder"
            );
        }
        let plain: BTreeSet<_> = self
            .files
            .iter()
            .filter(|f| !f.dir && f.link.is_none())
            .map(|f| f.path.as_str())
            .collect();
        let mut dirs = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for f in &self.files {
            ensure!(
                saves::portable(&f.path)
                    && seen.insert(f.path.to_lowercase())
                    && (&f.path == root
                        || f.path
                            .rsplit_once('/')
                            .is_some_and(|(p, _)| dirs.contains(p))),
                "Unsafe or ambiguous component path"
            );
            if let Some(target) = &f.link {
                ensure!(
                    self.schema == 2
                        && !f.dir
                        && !f.executable
                        && f.size == 0
                        && f.path != self.entry
                        && valid_link(&f.path, target),
                    "Invalid library link"
                );
                let parent = f.path.rsplit_once('/').context("Missing library folder")?.0;
                ensure!(
                    plain.contains(format!("{parent}/{target}").as_str()),
                    "Missing library target"
                );
            }
            if f.dir {
                ensure!(f.size == 0 && !f.executable, "Bad folder entry");
                dirs.insert(f.path.as_str());
            }
        }
        ensure!(
            self.size() > 0
                && self.blocks.len() as u64 == self.size().div_ceil(self.block_size as u64)
                && self
                    .blocks
                    .iter()
                    .all(|s| hash(s) || (self.schema == 2 && hash(raw_id(s)))),
            "Invalid block list"
        );
        Ok(())
    }
    pub fn package_root(&self, home: &Path) -> Result<PathBuf> {
        Ok(home
            .join("Installed")
            .join(self.id()?)
            .join(&self.files[0].path))
    }
    pub fn path(&self, home: &Path) -> Result<PathBuf> {
        Ok(home.join("Installed").join(self.id()?).join(&self.entry))
    }
    pub(crate) fn pack(
        source: &Path,
        title: String,
        kind: Kind,
        entry: &Path,
        v: &Vault,
        block_size: usize,
        report: impl FnMut(&'static str, u64, u64) -> Result<()>,
    ) -> Result<Self> {
        Self::pack_inner(source, title, kind, entry, v, block_size, report, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pack_checked(
        source: &Path,
        title: String,
        kind: Kind,
        entry: &Path,
        v: &Vault,
        block_size: usize,
        report: impl FnMut(&'static str, u64, u64) -> Result<()>,
        approval: Approval<'_>,
    ) -> Result<Self> {
        Self::pack_inner(
            source,
            title,
            kind,
            entry,
            v,
            block_size,
            report,
            Some(approval),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn pack_inner(
        source: &Path,
        title: String,
        kind: Kind,
        entry: &Path,
        v: &Vault,
        block_size: usize,
        mut report: impl FnMut(&'static str, u64, u64) -> Result<()>,
        approval: Option<Approval<'_>>,
    ) -> Result<Self> {
        ensure!((1..=BLOCK).contains(&block_size), "Invalid block size");
        let root = format!("{}/collection", v.root()?);
        if kind == Kind::Data && crate::engines::disc(source) {
            ensure!(
                entry == source && crate::engines::available(source),
                "Invalid disc image"
            );
        }
        let parent = source.parent().context("Invalid source")?;
        let mut data = Self {
            listed_id: String::new(),
            schema: 1,
            title,
            platform: if matches!(kind, Kind::Launcher | Kind::Engine(_)) {
                arch::probe(entry).unwrap_or_else(|_| arch::host())
            } else if matches!(kind, Kind::Runtime(_)) {
                arch::probe(entry)?
            } else {
                arch::host()
            },
            kind,
            entry: utf(entry.strip_prefix(parent)?)?.replace('\\', "/"),
            files: inventory(source)?,
            blocks: vec![],
            block_size,
        };
        ensure!(
            data.files.iter().any(|f| f.path == data.entry),
            "Entry is outside package"
        );
        if let Some(Approval::Listing(id)) = approval {
            ensure!(
                listing_id(&data.files)? == id,
                "Files changed since review. Cancel this transfer and review the folder again."
            );
        }
        let approved_blocks = if let Some(Approval::Contents(approval)) = approval {
            let (fingerprint, blocks) =
                asset_scan::fingerprint(source, entry, &data.files, block_size)?;
            ensure!(
                fingerprint == approval,
                "Files changed after approval. Review the backup again."
            );
            Some(blocks)
        } else {
            None
        };
        if data.kind.is_mod() {
            ensure!(
                source == entry
                    && source.is_dir()
                    && source.canonicalize()? == source
                    && data.files.iter().all(|f| f.link.is_none()),
                "Choose a dedicated mod folder without links."
            );
            #[cfg(unix)]
            for file in data.files.iter().filter(|f| !f.dir) {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    parent.join(&file.path).symlink_metadata()?.nlink() == 1,
                    "Mod folders cannot contain hard links."
                );
            }
        }
        let total = data.size();
        let mut done = 0;
        report("Checking vault", 0, total)?;
        let existing = v.run(&["lsf", "--files-only", &format!("{root}/blocks")])?;
        let known: BTreeSet<String> = existing.lines().map(String::from).collect();
        // Prevent concurrent first uploads creating duplicate folders on Drive.
        if known.is_empty() {
            v.run(&["mkdir", &format!("{root}/blocks")])?;
        }
        let mut verified = BTreeSet::new();
        let mut compressed = BTreeSet::new();
        report("Uploading & verifying", 0, total)?;
        let pipe = Pipeline {
            vault: v,
            root: &root,
            upload: Slots::new(UPLOADS),
            readback: Slots::new(READBACKS),
            buffers: Slots::new(2),
        };
        let mut buf = Vec::with_capacity(block_size);
        // Reserve positions in source order, but free slots in completion order.
        std::thread::scope(|scope| -> Result<()> {
            let (send, recv) = mpsc::channel::<Result<(String, u64, bool)>>();
            let mut finish = || -> Result<()> {
                let (key, n, gzip) = recv.recv()??;
                if gzip {
                    compressed.insert(key);
                }
                done += n;
                report("Uploading & verifying", done, total)
            };
            let mut active = 0;
            let mut index = 0;
            let mut emit = |buf: &mut Vec<u8>| -> Result<String> {
                let id = digest(buf.as_slice())?;
                // Only approved bytes may reach rclone, even if the source
                // changes between the preflight and the upload.
                if let Some(blocks) = &approved_blocks {
                    ensure!(
                        blocks.get(index) == Some(&id),
                        "Files changed during automatic backup"
                    );
                }
                index += 1;
                if verified.insert(id.clone()) {
                    let raw = known.contains(&id);
                    let zipped = known.contains(&format!("{id}.gz"));
                    let bytes = std::mem::take(buf);
                    let meter = crate::traffic::current();
                    let tx = send.clone();
                    let key = id.clone();
                    let pipe = &pipe;
                    let permit = pipe.buffers.acquire();
                    scope.spawn(move || {
                        crate::traffic::enter(meter);
                        let n = bytes.len() as u64;
                        let result = std::panic::catch_unwind(|| {
                            pipe.transfer_block(&key, bytes, raw, zipped, permit)
                        })
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Block worker stopped")));
                        let _ = tx.send(result.map(|gzip| (key, n, gzip)));
                    });
                    active += 1;
                    if active == UPLOADS + READBACKS {
                        finish()?;
                        active -= 1;
                    }
                } else {
                    buf.clear();
                }
                Ok(id)
            };
            for f in data.files.iter().filter(|f| !f.dir && f.link.is_none()) {
                let p = parent.join(&f.path);
                ensure!(p.symlink_metadata()?.is_file(), "Source changed");
                let mut file = fs::File::open(p)?;
                let mut remaining = f.size;
                while remaining > 0 {
                    let count = remaining.min((block_size - buf.len()) as u64) as usize;
                    let start = buf.len();
                    buf.resize(start + count, 0);
                    file.read_exact(&mut buf[start..])?;
                    remaining -= count as u64;
                    if buf.len() == block_size {
                        data.blocks.push(emit(&mut buf)?)
                    }
                }
            }
            if !buf.is_empty() {
                data.blocks.push(emit(&mut buf)?)
            }
            for _ in 0..active {
                finish()?;
            }
            Ok(())
        })?;
        if !compressed.is_empty() || data.files.iter().any(|f| f.link.is_some()) {
            data.schema = 2;
            for id in &mut data.blocks {
                if compressed.contains(id) {
                    id.push_str(".gz")
                }
            }
        }
        data.validate()?;
        report("Checking local files", total, total)?;
        ensure!(
            inventory(source)? == data.files && data.verify_local(parent)?,
            "Files changed during backup. Close the game and retry."
        );
        let bytes = serde_json::to_vec(&data)?;
        ensure!(bytes.len() <= MAX_INDEX, "Component index too large");
        data.listed_id = data.id()?;
        let dest = format!("{root}/index/{}.json", data.listed_id);
        report("Uploading backup index", total, total)?;
        put(v, &dest, &bytes)?;
        // Even a stop request after publication must allow the readback to finish.
        let progress = report("Verifying backup index", total, total);
        ensure!(
            get(v, &dest, MAX_INDEX)? == bytes,
            "Index verification failed"
        );
        progress?;
        Ok(data)
    }
    pub fn backup(
        source: &Path,
        title: String,
        kind: Kind,
        entry: &Path,
        v: &Vault,
    ) -> Result<Self> {
        Self::pack(source, title, kind, entry, v, BLOCK, |p, d, t| {
            crate::traffic::progress(p, d, t);
            Ok(())
        })
    }
    fn ranges(&self) -> impl Iterator<Item = Vec<(&FileInfo, u64, usize)>> {
        let mut files = self.files.iter().filter(|f| f.size > 0);
        let mut next = files.next();
        let mut offset = 0;
        (0..self.blocks.len()).map(move |_| {
            let mut ranges = vec![];
            let mut space = self.block_size;
            while let Some(f) = next {
                let size = (f.size - offset).min(space as u64) as usize;
                ranges.push((f, offset, size));
                space -= size;
                offset += size as u64;
                if offset == f.size {
                    next = files.next();
                    offset = 0
                }
                if space == 0 {
                    break;
                }
            }
            ranges
        })
    }
    fn verify_local(&self, dir: &Path) -> Result<bool> {
        for (id, ranges) in self.blocks.iter().zip(self.ranges()) {
            if !matches_block(dir, &ranges, id)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    // Only decode a bounded, single image. Never extract a cloud directory or
    // use a remote filename as a cache destination.
    pub(crate) fn cache_art(&self, home: &Path, v: &Vault, id: &str) -> Result<PathBuf> {
        self.validate()?;
        ensure!(
            matches!(self.kind, Kind::Cover | Kind::Art)
                && self.id()? == id
                && self.files.len() == 1
                && !self.files[0].dir
                && self.files[0].link.is_none()
                && !self.files[0].executable
                && self.size() > 0
                && self.size() <= 12 << 20
                && self.blocks.len() <= 12,
            "Invalid artwork"
        );
        asset_scan::check_root(home)?;
        let cache = home.join("Artwork");
        fs::create_dir_all(&cache)?;
        asset_scan::check_root(&cache)?;
        for ext in ["jpg", "png"] {
            let p = cache.join(format!("library-{id}.{ext}"));
            if p.try_exists()? {
                asset_scan::check_root(&p)?;
                ensure!(
                    p.is_file() && p.metadata()?.len() == self.size(),
                    "Artwork cache changed"
                );
                let mut file = fs::File::open(&p)?;
                for key in &self.blocks {
                    ensure!(
                        digest((&mut file).take(self.block_size as u64))? == raw_id(key),
                        "Artwork cache changed"
                    );
                }
                return Ok(p);
            }
        }
        let root = format!("{}/collection", v.root()?);
        let mut bytes = Vec::new();
        for key in &self.blocks {
            read_block(
                v,
                &root,
                key,
                self.block_size.min(self.size() as usize - bytes.len()),
                &mut bytes,
            )?;
        }
        ensure!(bytes.len() == self.size() as usize, "Incomplete artwork");
        let (ext, _) = metadata::decode_art(&bytes)?;
        let p = cache.join(format!("library-{id}.{ext}"));
        let mut tmp = tempfile::NamedTempFile::new_in(&cache)?;
        tmp.write_all(&bytes)?;
        tmp.persist_noclobber(&p)?;
        Ok(p)
    }
    fn verify_descriptor(&self, v: &Vault) -> Result<()> {
        self.validate()?;
        let root = format!("{}/collection", v.root()?);
        let id = self.id()?;
        let index = get(v, &format!("{root}/index/{id}.json"), MAX_INDEX)?;
        ensure!(digest(index.as_slice())? == id, "Backup descriptor changed");
        Ok(())
    }
    pub fn verify_remote(&self, v: &Vault) -> Result<()> {
        self.verify_descriptor(v)?;
        let root = format!("{}/collection", v.root()?);
        let unique = self.blocks.iter().collect::<BTreeSet<_>>();
        let total = unique.len() as u64;
        for (n, key) in unique.into_iter().enumerate() {
            traffic::progress("Reading back cloud backup", n as u64, total);
            read_block(v, &root, key, self.block_size, &mut std::io::sink())?;
        }
        Ok(())
    }
    pub fn verify_source(&self, path: &Path) -> Result<()> {
        ensure!(
            inventory(path)? == self.files
                && self.verify_local(path.parent().context("Missing parent")?)?,
            "Files changed since backup. Back up again before uninstalling."
        );
        Ok(())
    }
    pub(crate) fn unchanged(&self, dir: &Path) -> Result<()> {
        ensure!(
            dir.symlink_metadata()?.is_dir() && fs::read_dir(dir)?.count() == 1,
            "Unexpected install contents"
        );
        let actual = inventory(&dir.join(&self.files[0].path))?;
        ensure!(
            actual.len() == self.files.len()
                && actual.iter().zip(&self.files).all(|(a, b)| a.path == b.path
                    && a.size == b.size
                    && a.dir == b.dir
                    && a.link == b.link
                    && (!cfg!(unix) || a.executable == b.executable))
                && self.verify_local(dir)?,
            "Local files differ from backup. Nothing removed."
        );
        Ok(())
    }
    pub fn evict(&self, home: &Path, v: &Vault, protected: &[PathBuf]) -> Result<()> {
        self.remove_install(home, v, protected, RemovalMode::Permanent)
    }
    pub(crate) fn remove_install(
        &self,
        home: &Path,
        v: &Vault,
        protected: &[PathBuf],
        mode: RemovalMode,
    ) -> Result<()> {
        self.validate()?;
        let base = home.join("Installed");
        ensure!(
            base.symlink_metadata()?.is_dir(),
            "Linked installation root"
        );
        let id = self.id()?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(base.join(format!("{id}.lock")))?;
        lock.try_lock().context("Install in use")?;
        let dir = base.join(&id);
        let real = dir.canonicalize()?;
        for path in protected.iter().filter(|p| p.is_absolute()) {
            let path = path.canonicalize().unwrap_or_else(|_| path.clone());
            ensure!(
                !path.starts_with(&real) && !real.starts_with(&path),
                "A local save profile uses this location."
            );
        }
        if let RemovalMode::Trash { vault, profile } = mode {
            ensure!(
                dir.symlink_metadata()?.is_dir() && fs::read_dir(&dir)?.count() == 1,
                "Unexpected install contents"
            );
            integrity::check(profile, v, self, vault, &self.path(home)?)?;
            // Even a recent proof cannot guarantee the provider still has every byte.
            // Preserve the complete installation until the user empties Trash.
            #[cfg(not(test))]
            trash::delete(&dir)?;
            #[cfg(test)]
            fs::rename(&dir, home.join(format!("fixture-trash-{id}")))?;
            return Ok(());
        }
        self.unchanged(&dir)?;
        self.verify_remote(v)?;
        let quarantine = base.join(format!(".removing-{id}"));
        ensure!(
            !quarantine.try_exists()?,
            "A previous cleanup needs inspection."
        );
        fs::rename(&dir, &quarantine)?;
        if let Err(e) = self.unchanged(&quarantine) {
            fs::rename(&quarantine, &dir)?;
            return Err(e);
        }
        // Never recursively delete unknown contents, even if another process added files.
        for f in self.files.iter().rev() {
            let p = quarantine.join(&f.path);
            if f.dir {
                fs::remove_dir(p)?
            } else {
                fs::remove_file(p)?
            }
        }
        fs::remove_dir(quarantine)?;
        Ok(())
    }
    pub fn install(&self, home: &Path, v: &Vault) -> Result<usize> {
        self.install_tracked(home, v, None)
    }
    pub(crate) fn install_tracked(
        &self,
        home: &Path,
        v: &Vault,
        profile: Option<&Path>,
    ) -> Result<usize> {
        self.validate()?;
        let id = self.id()?;
        let root = format!("{}/collection", v.root()?);
        let raw = get(v, &format!("{root}/index/{id}.json"), MAX_INDEX)?;
        ensure!(digest(&raw[..])? == id, "Remote index changed");
        let base = home.join("Installed");
        fs::create_dir_all(&base)?;
        ensure!(
            base.symlink_metadata()?.is_dir(),
            "Linked installation root"
        );
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(base.join(format!("{id}.lock")))?;
        lock.try_lock().context("Install already running")?;
        let dest = base.join(&id);
        ensure!(
            !dest.try_exists()?,
            "Already installed. Existing files are protected."
        );
        let stage = base.join(format!(".partial-{id}"));
        folder(&stage)?;
        for f in &self.files {
            let path = stage.join(&f.path);
            if f.link.is_some() {
                continue;
            }
            if f.dir {
                folder(&path)?;
                continue;
            }
            if path.try_exists()? {
                let m = path.symlink_metadata()?;
                ensure!(m.is_file() && m.len() <= f.size, "Unsafe partial file");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(m.nlink() == 1, "Linked staging file");
                }
            } else {
                fs::File::create_new(&path)?;
            }
        }
        let mut reused = 0;
        let total = self.size();
        let mut done = 0;
        // Each block owns disjoint byte ranges. One writer commits verified
        // results immediately, even when an earlier request is still in flight.
        traffic::progress("Downloading & verifying", 0, total);
        restore_window(
            self.blocks.iter().zip(self.ranges()),
            |(key, ranges)| {
                let expected = ranges.iter().map(|r| r.2).sum::<usize>();
                let bytes = if matches_block(&stage, &ranges, key)? {
                    None
                } else {
                    let mut bytes = Vec::with_capacity(expected);
                    read_block(v, &root, key, self.block_size, &mut bytes)?;
                    ensure!(
                        bytes.len() == expected,
                        "Block length mismatch. Retry to resume."
                    );
                    Some(bytes)
                };
                Ok((ranges, expected, bytes))
            },
            |(ranges, expected, bytes)| {
                if let Some(bytes) = bytes {
                    let mut pos = 0;
                    for (f, offset, n) in ranges {
                        let mut file = fs::OpenOptions::new()
                            .write(true)
                            .open(stage.join(&f.path))?;
                        file.seek(SeekFrom::Start(offset))?;
                        file.write_all(&bytes[pos..pos + n])?;
                        pos += n;
                    }
                } else {
                    reused += 1;
                }
                done += expected as u64;
                traffic::progress_with_reuse("Downloading & verifying", done, total, reused as u64);
                Ok(())
            },
        )?;
        crate::traffic::progress("Checking local files", done, total);
        #[cfg(unix)]
        for f in self.files.iter().filter(|f| !f.dir && f.link.is_none()) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                stage.join(&f.path),
                fs::Permissions::from_mode(if f.executable { 0o755 } else { 0o644 }),
            )?;
        }
        // Resumed blocks only prove local content, never cloud availability.
        let track = profile.filter(|_| reused == 0 && !matches!(self.kind, Kind::Profile(_)));
        let before = track.and_then(|_| integrity::stamps(&stage.join(&self.files[0].path)).ok());
        ensure!(
            self.verify_local(&stage)?,
            "Local install verification failed"
        );
        ensure!(
            fs::read_dir(&stage)?.count() == 1,
            "Unexpected staging files"
        );
        for f in &self.files {
            if let Some(target) = &f.link {
                #[cfg(unix)]
                {
                    let p = stage.join(&f.path);
                    if p.is_symlink() {
                        ensure!(
                            fs::read_link(&p)? == Path::new(target),
                            "Unexpected staging link"
                        );
                    } else {
                        std::os::unix::fs::symlink(target, p)?;
                    }
                }
                #[cfg(not(unix))]
                bail!("Cannot restore a macOS library link on this filesystem: {target}");
            }
        }
        let actual = inventory(&stage.join(&self.files[0].path))?;
        ensure!(
            actual.len() == self.files.len()
                && actual.iter().zip(&self.files).all(|(a, b)| a.path == b.path
                    && a.size == b.size
                    && a.dir == b.dir
                    && a.link == b.link),
            "Unexpected install contents"
        );
        fs::rename(&stage, &dest)?;
        if let Some(profile) = track {
            integrity::record_readback(profile, v, self, &dest.join(&self.files[0].path), before);
        }
        Ok(reused)
    }
}
fn folder(p: &Path) -> Result<()> {
    match fs::create_dir(p) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(p.symlink_metadata()?.is_dir(), "Invalid staging directory")
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
// The rendezvous channel bounds decoded memory to one block per worker
// plus the block being written. Stop issuing work on failure, but retain
// other in-flight successes for the next attempt.
const RESTORE_WORKERS: usize = 6;
fn restore_window<I, T>(
    mut tasks: I,
    fetch: impl Fn(I::Item) -> Result<T> + Sync,
    mut commit: impl FnMut(T) -> Result<()>,
) -> Result<()>
where
    I: Iterator + Send,
    I::Item: Send,
    T: Send,
{
    let first = tasks.by_ref().take(RESTORE_WORKERS).collect::<Vec<_>>();
    let remaining = Mutex::new(tasks.fuse());
    let failed = std::sync::atomic::AtomicBool::new(false);
    let next = || {
        let mut tasks = remaining.lock().unwrap();
        if failed.load(std::sync::atomic::Ordering::Acquire) {
            None
        } else {
            tasks.next()
        }
    };
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        for task in first {
            let tx = tx.clone();
            let meter = traffic::current();
            let (fetch, failed, next) = (&fetch, &failed, &next);
            scope.spawn(move || {
                traffic::enter(meter);
                for task in std::iter::once(task).chain(std::iter::from_fn(next)) {
                    let result = fetch(task);
                    if result.is_err() {
                        failed.store(true, std::sync::atomic::Ordering::Release);
                    }
                    if tx.send(result).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut outcome = Ok(());
        for result in rx {
            match result {
                Ok(item) => commit(item)?,
                Err(error) if outcome.is_ok() => outcome = Err(error),
                Err(_) => {}
            }
        }
        outcome
    })
}

fn matches_block(dir: &Path, ranges: &[(&FileInfo, u64, usize)], key: &str) -> Result<bool> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    for (f, offset, n) in ranges {
        let mut file = fs::File::open(dir.join(&f.path))?;
        if file.metadata()?.len() < offset + *n as u64 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(*offset))?;
        std::io::copy(&mut file.take(*n as u64), &mut sha)?;
    }
    Ok(format!("{:x}", sha.finalize()) == raw_id(key))
}

fn raw_id(key: &str) -> &str {
    key.strip_suffix(".gz").unwrap_or(key)
}
impl Pipeline<'_> {
    fn transfer_block(
        &self,
        id: &str,
        bytes: Vec<u8>,
        raw: bool,
        zipped: bool,
        permit: Permit<'_>,
    ) -> Result<bool> {
        let n = bytes.len();
        let root = self.root;
        let v = self.vault;
        let mut gzip = !raw && zipped;
        if !raw && !zipped {
            let mut file = tempfile::NamedTempFile::new()?;
            if n >= 4096 {
                let mut enc = flate2::write::GzEncoder::new(&mut file, flate2::Compression::fast());
                enc.write_all(&bytes)?;
                enc.finish()?;
                gzip = file.as_file().metadata()?.len() < n as u64;
            }
            if !gzip {
                file.as_file().set_len(0)?;
                file.rewind()?;
                file.write_all(&bytes)?;
            }
            drop(bytes);
            drop(permit);
            let _upload = self.upload.acquire();
            let suffix = if gzip { ".gz" } else { "" };
            v.run(&[
                "copyto",
                "--ignore-existing",
                // A crypt-wrapped 32 MiB block slightly exceeds 32 MiB.
                // Keep the whole block in one Drive request. A retry is bounded
                // to this object. Other providers ignore the Drive backend flag.
                "--drive-upload-cutoff",
                "40M",
                "--buffer-size",
                "1M",
                utf(file.path())?,
                &format!("{root}/blocks/{id}{suffix}"),
            ])?;
        } else {
            drop(bytes);
            drop(permit);
        }
        let key = if gzip { format!("{id}.gz") } else { id.into() };
        let _readback = self.readback.acquire();
        read_block(v, root, &key, n, &mut std::io::sink())?;
        Ok(gzip)
    }
}
// Bound both encoded and decoded lengths. Hash original bytes even when
// verifying a compressed remote object with no local output.
fn read_block(v: &Vault, root: &str, key: &str, max: usize, out: &mut impl Write) -> Result<()> {
    let mut child = v
        .cmd()
        .args([
            "cat",
            "--buffer-size",
            "1M",
            &format!("{root}/blocks/{key}"),
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let stream = crate::traffic::Download(child.stdout.take().unwrap()).take(max as u64 + 1);
    let result = decode(stream, key, max, out);
    let status = child.wait()?;
    ensure!(status.success(), "Missing cloud block");
    result
}
fn decode(input: impl Read, key: &str, max: usize, out: &mut impl Write) -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut raw = std::io::BufReader::with_capacity(128 * 1024, input);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut n = 0;
    {
        let mut stream: Box<dyn Read + '_> = if key.ends_with(".gz") {
            Box::new(flate2::bufread::GzDecoder::new(&mut raw))
        } else {
            Box::new(&mut raw)
        };
        loop {
            let count = stream.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            n += count;
            ensure!(n <= max, "Oversized decoded block");
            hasher.update(&buffer[..count]);
            out.write_all(&buffer[..count])?;
        }
    }
    ensure!(
        raw.read(&mut buffer)? == 0 && format!("{:x}", hasher.finalize()) == raw_id(key),
        "Backup damaged. Local copy retained."
    );
    Ok(())
}
pub(crate) fn put(v: &Vault, dest: &str, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(bytes)?;
    v.run(&["copyto", "--ignore-existing", utf(tmp.path())?, dest])?;
    Ok(())
}
pub(crate) fn get(v: &Vault, src: &str, max: usize) -> Result<Vec<u8>> {
    let mut child = v.cmd().args(["cat", src]).stdout(Stdio::piped()).spawn()?;
    let mut b = vec![];
    let result = crate::traffic::Download(child.stdout.take().unwrap())
        .take(max as u64 + 1)
        .read_to_end(&mut b);
    let status = child.wait()?;
    result?;
    if !status.success() || b.len() > max {
        bail!("Missing or oversized cloud object. Check storage and retry.")
    }
    Ok(b)
}
pub fn list(v: &Vault) -> Result<Vec<Snapshot>> {
    list_with(v, |id, path| decode_index(id, &get(v, path, MAX_INDEX)?))
}

fn decode_index(id: &str, bytes: &[u8]) -> Result<Snapshot> {
    ensure!(digest(bytes)? == id, "Index checksum mismatch");
    let mut item: Snapshot = serde_json::from_slice(bytes)?;
    item.validate()?;
    item.listed_id = id.into();
    Ok(item)
}

fn list_with(
    v: &Vault,
    mut read: impl FnMut(&str, &str) -> Result<Snapshot>,
) -> Result<Vec<Snapshot>> {
    let root = format!("{}/collection/index", v.root()?);
    let mut snapshots = vec![];
    for name in v.run(&["lsf", "--files-only", &root])?.lines() {
        let Some(id) = name.strip_suffix(".json").filter(|s| hash(s)) else {
            continue;
        };
        let item = read(id, &format!("{root}/{name}"))?;
        if !matches!(item.kind, Kind::Profile(_)) {
            snapshots.push(item);
        }
    }
    snapshots.sort_by_key(|s| s.title.to_lowercase());
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_restore_block_does_not_hold_back_next_request() -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        let rx = Mutex::new(rx);
        let mut completed = Vec::new();
        restore_window(
            0..RESTORE_WORKERS + 1,
            |n| {
                if n == 0 {
                    rx.lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(5))?;
                }
                Ok(n)
            },
            |n| {
                completed.push(n);
                if n == RESTORE_WORKERS {
                    tx.send(())?;
                }
                Ok(())
            },
        )?;
        assert!(
            completed
                .iter()
                .take_while(|n| **n != 0)
                .any(|n| *n == RESTORE_WORKERS)
        );
        completed.sort_unstable();
        assert_eq!(completed, (0..=RESTORE_WORKERS).collect::<Vec<_>>());
        Ok(())
    }
    #[test]
    #[ignore = "requires disposable testcrypt vault"]
    fn resume_fresh_install_and_detect_corruption() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable fixture required"
        );
        let tmp = tempfile::tempdir()?;
        let v = Vault {
            bin: "rclone".into(),
            name: "testcrypt".into(),
        };
        let source = tmp.path().join("Assets");
        fs::create_dir_all(source.join("empty"))?;
        fs::write(source.join("a"), b"abc")?;
        fs::write(source.join("b"), b"defghijkl")?;
        let snap = Snapshot::pack(
            &source,
            "Example".into(),
            Kind::Data,
            &source,
            &v,
            5,
            |_, _, _| Ok(()),
        )?;
        let again = Snapshot::pack(
            &source,
            "Example".into(),
            Kind::Data,
            &source,
            &v,
            5,
            |_, _, _| Ok(()),
        )?;
        assert_eq!(snap.id()?, again.id()?);
        let home = tmp.path().join("fresh");
        let index = list(&v)?
            .into_iter()
            .find(|x| x.id().ok() == snap.id().ok())
            .unwrap();
        fs::remove_dir_all(&source)?;
        let bad = format!("{}/collection/blocks/{}", v.root()?, index.blocks[1]);
        v.run(&["deletefile", &bad])?;
        put(&v, &bad, b"wrong")?;
        assert!(index.install(&home, &v).is_err());
        assert!(!index.path(&home)?.exists());
        let stage = home
            .join("Installed")
            .join(format!(".partial-{}", index.id()?));
        // The third block can finish before the damaged second block.
        assert_eq!(fs::read(stage.join("Assets/b"))?, b"de\0\0\0\0\0kl");
        v.run(&["deletefile", &bad])?;
        put(&v, &bad, b"fghij")?;
        assert_eq!(index.install(&home, &v)?, 2);
        let installed = index.path(&home)?;
        assert_eq!(fs::read(installed.join("b"))?, b"defghijkl");
        assert!(installed.join("empty").is_dir());
        fs::write(installed.join("a"), b"mine")?;
        assert!(index.install(&home, &v).is_err());
        assert_eq!(fs::read(installed.join("a"))?, b"mine");
        assert!(index.evict(&home, &v, &[]).is_err());
        fs::write(installed.join("a"), b"abc")?;
        fs::write(installed.join("extra"), b"save")?;
        assert!(index.evict(&home, &v, &[]).is_err());
        fs::remove_file(installed.join("extra"))?;
        assert!(
            index
                .evict(&home, &v, std::slice::from_ref(&installed))
                .is_err()
        );
        v.run(&["deletefile", &bad])?;
        assert!(index.evict(&home, &v, &[]).is_err());
        assert!(installed.exists());
        put(&v, &bad, b"fghij")?;
        index.evict(&home, &v, &[])?;
        assert!(!installed.exists());
        index.install(&home, &v)?;
        assert_eq!(fs::read(installed.join("b"))?, b"defghijkl");
        let mut invalid = index;
        invalid.files[1].path = "Assets/../escape".into();
        assert!(invalid.validate().is_err());
        Ok(())
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    #[test]
    fn bounded_decode() -> Result<()> {
        let data = vec![42; 10000];
        let key = format!("{}.gz", digest(&data[..])?);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&data)?;
        let mut encoded = encoder.finish()?;
        let mut output = vec![];
        decode(&encoded[..], &key, data.len(), &mut output)?;
        assert_eq!(data, output);
        assert!(decode(&encoded[..], &key, data.len() - 1, &mut std::io::sink()).is_err());
        encoded.push(1);
        assert!(decode(&encoded[..], &key, data.len(), &mut std::io::sink()).is_err());
        assert!(decode(&encoded[..5], &key, data.len(), &mut std::io::sink()).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "requires disposable crypt"]
    fn compressed_roundtrip() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "disposable"
        );
        let tmp = tempfile::tempdir()?;
        let v = Vault {
            bin: "rclone".into(),
            name: "compressedfixture".into(),
        };
        let app = tmp.path().join("Fixture.app");
        let dir = app.join("Contents/Frameworks");
        fs::create_dir_all(&dir)?;
        let link = dir.join("alias.dylib");
        std::os::unix::fs::symlink("../escape.dylib", &link)?;
        assert!(inventory(&app).is_err());
        fs::remove_file(&link)?;
        fs::write(dir.join("real.dylib"), vec![88; 16384])?;
        std::os::unix::fs::symlink("real.dylib", &link)?;
        let pack = || {
            Snapshot::pack(
                &app,
                "Fixture".into(),
                Kind::Data,
                &app,
                &v,
                4096,
                |_, _, _| Ok(()),
            )
        };
        let snap = pack()?;
        assert_eq!(snap.schema, 2);
        assert_eq!(snap.blocks.len(), 4);
        assert!(snap.blocks.iter().all(|k| k.ends_with(".gz")));
        assert_eq!(snap.id()?, pack()?.id()?);
        snap.verify_remote(&v)?;
        snap.install(tmp.path(), &v)?;
        let restored = snap.path(tmp.path())?;
        snap.verify_source(&restored)?;
        assert_eq!(
            fs::read_link(restored.join("Contents/Frameworks/alias.dylib"))?,
            Path::new("real.dylib")
        );
        Ok(())
    }
}
