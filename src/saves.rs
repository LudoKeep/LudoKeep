//! Immutable save history. A revision is published only after its blobs verify.
//! Parent links (rather than device clocks) determine concurrent edits.
use super::*;
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use vault::digest;

type Files = BTreeMap<String, String>;
type Catalog = BTreeMap<String, Revision>;
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Profile {
    pub group: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    pub enabled: bool,
    pub approved_remote: String,
    pub key: String,
    pub folders: [String; 3],
    pub slots: bool,
    pub minutes: u32,
}
pub const PLATFORM: usize = if cfg!(windows) {
    1
} else if cfg!(target_os = "macos") {
    0
} else {
    2
};
impl Profile {
    // A restored policy alone has no local files to inspect, archive or delete.
    pub(crate) fn unbound(&self) -> bool {
        self.enabled && self.approved_remote.is_empty() && self.folders[PLATFORM].is_empty()
    }
    pub(crate) fn can_restore_copy(&self) -> bool {
        self == &Self::default() || (self.unbound() && self.folders.iter().all(String::is_empty))
    }
    pub(crate) fn portable_settings(&self) -> ludokeep::journal::SaveSettings {
        ludokeep::journal::SaveSettings {
            custom: self.custom,
            enabled: self.enabled,
            key: self.key.clone(),
            group: self.group.clone(),
            minutes: self.minutes,
            slots: self.slots,
            include: self.include.clone(),
            exclude: self.exclude.clone(),
        }
    }
    pub(crate) fn apply_settings(
        &mut self,
        value: &ludokeep::journal::SaveSettings,
        binding_changed: bool,
    ) {
        // Existing permission covers the same scope at a different cadence only.
        let mut old = self.portable_settings();
        old.minutes = value.minutes;
        if binding_changed || old != *value {
            self.approved_remote.clear();
        }
        self.custom = value.custom;
        self.enabled = value.enabled;
        self.key.clone_from(&value.key);
        self.group.clone_from(&value.group);
        self.minutes = value.minutes;
        self.slots = value.slots;
        self.include.clone_from(&value.include);
        self.exclude.clone_from(&value.exclude);
    }
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(&self.folders[PLATFORM])
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.key.is_empty()
                && self.key.len() <= 64
                && self
                    .key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "Use a save ID of 1–64 letters, numbers, underscores or dashes."
        );
        ensure!(
            self.group.is_empty() || ludokeep::identifier(&self.group),
            "Invalid save group"
        );
        for pattern in self.include.iter().chain(&self.exclude) {
            ludokeep::pattern(pattern)?;
        }
        let p = self.folder();
        ensure!(
            p.is_absolute() && p.parent().is_some() && p.is_dir(),
            "Pick an existing save folder on this computer."
        );
        let root = p.canonicalize()?;
        for protected in [
            dirs::home_dir(),
            dirs::desktop_dir(),
            dirs::document_dir(),
            dirs::data_local_dir(),
            dirs::download_dir(),
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                !protected.canonicalize().is_ok_and(|v| v.starts_with(&root)),
                "Select a dedicated save subfolder."
            );
        }
        ensure!(
            !p.symlink_metadata()?.is_symlink(),
            "Select the real save folder, not a link."
        );
        Ok(())
    }
    fn matches(&self, s: &str) -> bool {
        let hit = |p: &String| {
            ludokeep::pattern(p).is_ok_and(|v| {
                v.matches_with(
                    s,
                    glob::MatchOptions {
                        case_sensitive: false,
                        require_literal_separator: true,
                        require_literal_leading_dot: true,
                    },
                )
            })
        };
        if (!self.include.is_empty() && !self.include.iter().any(hit))
            || self.exclude.iter().any(hit)
        {
            return false;
        }
        if !self.slots {
            return true;
        }
        let s = s.to_ascii_lowercase();
        s.strip_prefix("gtasasf")
            .and_then(|v| v.strip_suffix(".b"))
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|n| n.is_ascii_digit()))
    }
}
fn hash_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn safe(s: &str) -> bool {
    portable(s) && !s.split('/').any(|part| part.starts_with('.'))
}
pub(crate) fn portable(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && s.split('/').all(|part| {
            let upper = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.ends_with([' ', '.'])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
                && !matches!(upper.as_str(), "AUX" | "CON" | "NUL" | "PRN")
                && !(upper.len() == 4
                    && (upper.starts_with("COM") || upper.starts_with("LPT"))
                    && upper.ends_with(|c: char| c.is_ascii_digit()))
        })
}
pub(crate) fn scan(cfg: &Profile) -> Result<Files> {
    fn walk(cfg: &Profile, path: &Path, prefix: &str, out: &mut Files) -> Result<()> {
        ensure!(
            prefix.matches('/').count() < 32,
            "Save folder too deeply nested"
        );
        for e in fs::read_dir(path)? {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Non-UTF8 save name"))?;
            if name.starts_with('.') {
                continue;
            }
            let key = format!("{prefix}{name}");
            let kind = e.file_type()?;
            let flat = !cfg.include.is_empty()
                && cfg
                    .include
                    .iter()
                    .all(|p| !p.contains('/') && !p.contains("**"));
            if (kind.is_dir() && (cfg.slots || flat)) || (!kind.is_dir() && !cfg.matches(&key)) {
                continue;
            }
            ensure!(safe(&key), "Unsupported save path: {key}");

            if kind.is_dir() {
                walk(cfg, &e.path(), &format!("{key}/"), out)?
            } else {
                ensure!(kind.is_file(), "Refusing linked or special files.");
                ensure!(
                    out.len() < 10000,
                    "Too many files. Pick a smaller save folder."
                );
                out.insert(key, digest(fs::File::open(e.path())?)?);
            }
        }
        Ok(())
    }
    cfg.validate()?;
    let mut out = Files::new();
    walk(cfg, &cfg.folder(), "", &mut out)?;
    Ok(out)
}
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}
#[derive(Clone, Serialize, Deserialize, Debug)]
struct Revision {
    parents: Vec<String>,
    utc: i64,
    platform: String,
    files: Files,
}
#[derive(Clone, Default, Debug)]
pub struct View {
    pub recovery_folders: Vec<(PathBuf, i64)>,
    pub entries: BTreeMap<String, Vec<(String, bool)>>,
    pub preview: Option<(String, String, ColorImage)>,
    pub timestamps: BTreeMap<String, i64>,
    pub versions: Vec<(String, String, bool)>,
    pub local: usize,
    pub conflict: bool,
    pub stamp: String,
    pub waiting: bool,
}
#[derive(Clone)]
pub enum Op {
    Inspect,
    Preview(String, String),
    One(String, String, String),
    Preflight,
    Tick,
    Finish,
    Sync,
    Choose(String, Option<String>),
}
#[derive(PartialEq, Debug)]
enum Decision {
    Equal,
    Push,
    Pull,
    Conflict,
}
fn decide(local: &Files, base: Option<&Files>, heads: &[&Files]) -> Decision {
    use Decision::*;
    match heads {
        [] if base.is_some() => Conflict,
        [] if local.is_empty() => Equal,
        [] => Push,
        [cloud] if *cloud == local => Equal,
        [cloud] if Some(*cloud) == base && !local.is_empty() => Push,
        [_] if Some(local) == base || local.is_empty() => Pull,
        _ => Conflict,
    }
}
struct Store<'a> {
    cfg: &'a Profile,
    v: &'a Vault,
    root: String,
    cache: PathBuf,
    baseline: PathBuf,
}
impl Store<'_> {
    fn history(&self) -> Result<Catalog> {
        let folder = format!("{}/history", self.root);
        let mut all = Catalog::new();
        for name in self.v.run(&["lsf", "--files-only", &folder])?.lines() {
            let Some(id) = name.strip_suffix(".json").filter(|v| hash_ok(v)) else {
                continue;
            };
            let path = self.cache.join(name);
            let bytes = if path.try_exists()? {
                fs::read(&path)?
            } else {
                let raw = self
                    .v
                    .run(&["cat", &format!("{folder}/{name}")])?
                    .into_bytes();
                ensure!(digest(&raw[..])? == id, "Cloud history checksum mismatch.");
                write_atomic(&path, &raw)?;
                raw
            };
            ensure!(digest(&bytes[..])? == id, "Local history cache damaged.");
            let r: Revision = serde_json::from_slice(&bytes)?;
            ensure!(
                r.files.len() <= 10000
                    && r.files
                        .iter()
                        .all(|(k, v)| safe(k) && self.cfg.matches(k) && hash_ok(v)),
                "History contains incompatible save paths. Check the save ID and filter."
            );
            all.insert(id.into(), r);
        }
        for r in all.values() {
            ensure!(
                r.parents.iter().all(|p| all.contains_key(p)),
                "Remote history incomplete. Retry before syncing."
            );
        }
        Ok(all)
    }
    fn publish(
        &self,
        files: &Files,
        parents: &[String],
        local: bool,
        unchanged: Option<&Files>,
    ) -> Result<(String, Revision)> {
        let tmp = tempfile::tempdir_in(&self.cache)?;
        let blobs = tmp.path().join("blobs");
        fs::create_dir(&blobs)?;
        if local {
            for (path, id) in files {
                if unchanged.and_then(|set| set.get(path)) == Some(id) {
                    continue;
                }
                let dest = blobs.join(id);
                if dest.exists() {
                    continue;
                }
                let src = checked_path(&self.cfg.folder(), path, false)?;
                fs::copy(src, &dest)?;
                ensure!(
                    digest(fs::File::open(&dest)?)? == *id,
                    "A save changed during backup. Retry."
                );
            }
            let target = format!("{}/blobs", self.root);
            let from = blobs.to_str().context("Use a UTF-8 cache path")?;
            self.v.run(&[
                "copy",
                "--immutable",
                "--ignore-existing",
                "--no-traverse",
                from,
                &target,
            ])?;
            self.v
                .run(&["check", "--one-way", "--download", from, &target])?;
            ensure!(
                &scan(self.cfg)? == files,
                "A save changed during backup. Retry."
            );
        }
        let r = Revision {
            files: files.clone(),
            parents: parents.to_vec(),
            platform: std::env::consts::OS.into(),
            utc: DateTime::<Utc>::from(std::time::SystemTime::now()).timestamp_millis(),
        };
        let bytes = serde_json::to_vec(&r)?;
        let id = digest(&bytes[..])?;
        let path = self.cache.join(format!("{id}.json"));
        write_atomic(&path, &bytes)?;
        let target = format!("{}/history/{id}.json", self.root);
        self.v.run(&[
            "copyto",
            "--immutable",
            path.to_str().context("Invalid local path")?,
            &target,
        ])?;
        ensure!(
            self.v.run(&["cat", &target])?.as_bytes() == bytes,
            "Cloud revision verification failed."
        );
        Ok((id, r))
    }
    fn pull(&self, before: &Files, after: &Files) -> Result<()> {
        let dir = self.cfg.folder();
        let tmp = tempfile::Builder::new()
            .prefix(".ludokeep-stage-")
            .tempdir_in(&dir)?;
        let blobs = tmp.path().join("blobs");
        fs::create_dir(&blobs)?;
        let mut needed = BTreeSet::new();
        for (path, id) in after {
            if before.get(path) != Some(id) {
                needed.insert(id.clone());
            }
        }
        if !needed.is_empty() {
            let list = tmp.path().join("files");
            fs::write(&list, needed.iter().cloned().collect::<Vec<_>>().join("\n"))?;
            self.v.run(&[
                "copy",
                "--no-traverse",
                "--files-from-raw",
                list.to_str().context("Invalid save path")?,
                &format!("{}/blobs", self.root),
                blobs.to_str().context("Invalid save path")?,
            ])?;
            for id in needed {
                ensure!(
                    digest(fs::File::open(blobs.join(&id))?)? == id,
                    "Save checksum mismatch. No local changes made."
                );
            }
        }
        ensure!(
            scan(self.cfg)? == *before,
            "Local files changed. Refresh first."
        );
        let recovery = tempfile::Builder::new()
            .prefix(".ludokeep-recovery-")
            .tempdir_in(&dir)?;
        let mut moved = Vec::new();
        let mut added = Vec::new();
        let result = (|| -> Result<()> {
            for (name, hash) in before {
                if after.get(name) == Some(hash) {
                    continue;
                }
                let original = checked_path(&dir, name, false)?;
                let old = recovery.path().join(name);
                fs::create_dir_all(old.parent().unwrap())?;
                fs::rename(&original, &old)?;
                moved.push((old.clone(), original));
                ensure!(
                    digest(fs::File::open(old)?)? == *hash,
                    "Local save changed."
                );
            }
            for (name, hash) in after {
                if before.get(name) == Some(hash) {
                    continue;
                }
                let target = checked_path(&dir, name, true)?;
                let f = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
                fs::copy(blobs.join(hash), f.path())?;
                f.as_file().sync_all()?;
                f.persist_noclobber(&target)?;
                added.push(target);
            }
            ensure!(scan(self.cfg)? == *after, "Restore verification failed.");
            Ok(())
        })();
        if result.is_err() {
            for p in added {
                let _ = fs::remove_file(p);
            }
            for (old, target) in moved.iter().rev() {
                if !target.exists() {
                    let _ = fs::rename(old, target);
                }
            }
        }
        if !moved.is_empty() {
            let _ = recovery.keep();
        }
        result
    }
}
fn checked_path(dir: &Path, name: &str, create: bool) -> Result<PathBuf> {
    ensure!(safe(name), "Invalid save path");
    let mut full = dir.to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        full.push(part);
        if parts.peek().is_some() {
            if create && !full.try_exists()? {
                fs::create_dir(&full)?
            }
            ensure!(full.symlink_metadata()?.is_dir(), "Unsafe save subfolder.");
        } else if !create {
            ensure!(full.symlink_metadata()?.is_file(), "Unsafe save file.")
        }
    }
    Ok(full)
}
fn tips(all: &Catalog) -> Vec<String> {
    let parents = all
        .values()
        .flat_map(|r| r.parents.iter())
        .collect::<BTreeSet<_>>();
    all.keys()
        .filter(|k| !parents.contains(k))
        .cloned()
        .collect()
}
// These are local rollback copies made by Store::pull, distinct from
// encrypted library recovery points. Inspect directory metadata only.
fn recovery_folders(folder: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(items) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in items.flatten().take(12_000) {
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|s| s.strip_prefix(".ludokeep-recovery-"))
            .is_some_and(|tail| tail.len() == 6 && tail.bytes().all(|c| c.is_ascii_alphanumeric()))
        {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.is_dir()
            && let Ok(time) = meta.modified()
        {
            out.push((entry.path(), DateTime::<Utc>::from(time).timestamp_millis()));
        }
    }
    out.sort_unstable_by_key(|(_, time)| std::cmp::Reverse(*time));
    out.truncate(12);
    out
}
fn describe(
    cfg: &Profile,
    all: &Catalog,
    local: &Files,
    conflict: bool,
    waiting: bool,
) -> Result<View> {
    let heads = tips(all);
    let stamp = digest(serde_json::to_vec(&(local, &heads))?.as_slice())?;
    let mut ids: Vec<_> = all.keys().cloned().collect();
    ids.sort_by_key(|id| std::cmp::Reverse(all[id].utc));
    let versions = ids
        .into_iter()
        .map(|id| {
            let r = &all[&id];
            let date = DateTime::<Utc>::from_timestamp_millis(r.utc).unwrap_or_default();
            let text = format!(
                "{} UTC    ·    {}    ·    {} file{}",
                date.format("%d %b %Y  %H:%M:%S"),
                match r.platform.as_str() {
                    "macos" => "macOS",
                    "windows" => "Windows",
                    "linux" => "Linux",
                    _ => "Other",
                },
                r.files.len(),
                if r.files.len() == 1 { "" } else { "s" }
            );
            let head = heads.contains(&id);
            (id, text, head)
        })
        .collect();
    let entries = all
        .iter()
        .map(|(id, r)| {
            (
                id.clone(),
                r.files
                    .iter()
                    .map(|(name, hash)| (name.clone(), local.get(name) != Some(hash)))
                    .collect(),
            )
        })
        .collect();
    Ok(View {
        recovery_folders: recovery_folders(&cfg.folder()),
        timestamps: all.iter().map(|(id, r)| (id.clone(), r.utc)).collect(),
        entries,
        preview: None,
        versions,
        local: local.len(),
        conflict,
        stamp,
        waiting,
    })
}
pub fn sync(cfg: &Profile, v: &Vault, home: &Path, op: Op) -> Result<View> {
    cfg.validate()?;
    ensure!(
        cfg.enabled && !v.name.is_empty() && cfg.approved_remote == v.name,
        "Cloud saves paused. Choose the previous encrypted remote or apply settings to approve the selected destination."
    );
    let mut root = format!("{}/saves/{}", v.root()?, cfg.key);
    if !cfg.group.is_empty() {
        root.push('/');
        root.push_str(&cfg.group)
    }
    let cache = home.join("SaveHistory").join(digest(root.as_bytes())?);
    fs::create_dir_all(&cache)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(cache.join("sync.lock"))?;
    lock.try_lock().context("A save sync is already running.")?;
    let baseline = cache.join(format!(
        "{}.base",
        digest(cfg.folder().as_os_str().as_encoded_bytes())?
    ));
    let s = Store {
        cfg,
        v,
        root,
        cache,
        baseline,
    };
    let mut all = s.history()?;
    let heads = tips(&all);
    let local = scan(cfg)?;
    let base = if s.baseline.try_exists()? {
        Some(fs::read_to_string(&s.baseline)?)
    } else {
        None
    };
    let known = base.as_ref().and_then(|id| all.get(id));
    let dir = if base.is_some() && known.is_none() {
        Decision::Conflict
    } else {
        decide(
            &local,
            known.map(|r| &r.files),
            &heads.iter().map(|id| &all[id].files).collect::<Vec<_>>(),
        )
    };
    let mut current = describe(
        cfg,
        &all,
        &local,
        dir == Decision::Conflict,
        dir != Decision::Equal,
    )?;
    if let Op::Preview(id, name) = op {
        let hash = all
            .get(&id)
            .and_then(|r| r.files.get(&name))
            .context("Screenshot unavailable")?;
        let out = v
            .cmd()
            .args([
                "cat",
                "--count",
                "8388609",
                &format!("{}/blobs/{hash}", s.root),
            ])
            .output()?;
        ensure!(
            out.status.success()
                && out.stdout.len() <= 8388608
                && digest(&out.stdout[..])? == *hash,
            "Screenshot missing, damaged or larger than 8 MiB."
        );
        let mut reader =
            image::ImageReader::new(std::io::Cursor::new(out.stdout)).with_guessed_format()?;
        ensure!(
            matches!(
                reader.format(),
                Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
            ),
            "Expected a PNG or JPEG screenshot."
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        let img = reader.decode()?.thumbnail(720, 400).to_rgba8();
        current.preview = Some((
            id,
            name,
            ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            ),
        ));
        return Ok(current);
    }
    if let Op::One(stamp, id, name) = op {
        ensure!(
            current.stamp == stamp && dir == Decision::Equal && heads.len() == 1,
            "Sync and review changes before restoring a file."
        );
        let hash = all
            .get(&id)
            .and_then(|r| r.files.get(&name))
            .context("File unavailable")?;
        ensure!(local.get(&name) != Some(hash), "Already current");
        let mut desired = local.clone();
        desired.insert(name, hash.clone());
        ensure!(desired.len() <= 10000, "Too many save files");
        s.pull(&local, &desired)?;
        let (new, _) = s.publish(&desired, &heads, false, None)?;
        write_atomic(&s.baseline, new.as_bytes())?;
        let actual = s.history()?;
        return describe(cfg, &actual, &desired, tips(&actual) != [new], false);
    }
    let mut choice = None;
    if let Op::Choose(stamp, revision) = op {
        ensure!(
            stamp == current.stamp,
            "Saves changed since review. Refresh before choosing."
        );
        if let Some(id) = &revision {
            ensure!(all.contains_key(id), "Version unavailable.")
        }
        choice = Some(revision);
    } else if matches!(op, Op::Inspect)
        || dir == Decision::Conflict
        || (matches!(op, Op::Tick | Op::Finish) && dir == Decision::Pull)
    {
        return Ok(current);
    }

    let target = match choice {
        Some(Some(id)) => Some(id),
        Some(None) => {
            ensure!(
                !local.is_empty(),
                "Cannot replace cloud progress with an empty folder."
            );
            None
        }
        None if dir == Decision::Equal => {
            if let Some(head) = heads.first() {
                write_atomic(&s.baseline, head.as_bytes())?;
            }
            return Ok(current);
        }
        None if dir == Decision::Pull => Some(heads[0].clone()),
        _ => None,
    };
    let id = if let Some(id) = target {
        let desired = all[&id].files.clone();
        if desired != local {
            s.pull(&local, &desired)?
        }
        if heads.len() == 1 && heads[0] == id {
            id
        } else {
            let (new, r) = s.publish(&desired, &heads, false, None)?;
            all.insert(new.clone(), r);
            new
        }
    } else {
        let (id, r) = s.publish(
            &local,
            &heads,
            true,
            if heads.len() == 1 {
                Some(&all[&heads[0]].files)
            } else {
                None
            },
        )?;
        all.insert(id.clone(), r);
        id
    };
    write_atomic(&s.baseline, id.as_bytes())?;
    let result = &all[&id].files;
    let actual = s.history()?;
    let divergent = tips(&actual) != [id];
    describe(cfg, &actual, result, divergent, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_and_filters() {
        for bad in [
            "",
            "..",
            "/x",
            "a/../b",
            "x\\y",
            "c:test",
            "NUL.txt",
            "a/.config",
            "a/con",
        ] {
            assert!(!safe(bad));
        }
        let cfg = Profile {
            slots: true,
            ..Default::default()
        };
        assert!(cfg.matches("GTASAsf12.b"));
        assert!(!cfg.matches("SAMP/chatlog.txt"));
    }
    #[test]
    #[ignore = "isolated crypt fixture only"]
    fn two_devices() -> Result<()> {
        let root = tempfile::tempdir()?;
        let a = root.path().join("Mac");
        let b = root.path().join("Other");
        fs::create_dir_all(a.join("user"))?;
        fs::create_dir(&b)?;
        let v = Vault {
            bin: "rclone".into(),
            name: "testcrypt".into(),
        };
        let profile = |d: &Path| {
            let mut p = Profile {
                key: "fixture".into(),
                approved_remote: "testcrypt".into(),
                enabled: true,
                ..Default::default()
            };
            p.folders[PLATFORM] = d.to_str().unwrap().into();
            p
        };
        let run = |d: &Path, op| sync(&profile(d), &v, root.path(), op);
        let pa = a.join("user/save");
        let pb = b.join("user/save");
        fs::write(&pa, b"first")?;
        let first = run(&a, Op::Preflight)?;
        assert_eq!(first.versions.len(), 1);
        let archive = root.path().join("sample.zip");
        fs::write(&archive, b"archive")?;
        let backup = v.upload("Shared storage", &archive)?;
        assert!(v.list()?.contains(&backup));
        assert!(
            v.run(&["lsf", "--recursive", "--files-only", &v.root()?])?
                .contains("saves/fixture/history/")
        );
        let mut changed = v.clone();
        changed.name = "different".into();
        assert!(sync(&profile(&a), &changed, root.path(), Op::Sync).is_err());
        run(&b, Op::Preflight)?;
        assert_eq!(fs::read(&pb)?, b"first");
        fs::write(&pa, b"second")?;
        run(&a, Op::Tick)?;
        assert!(run(&b, Op::Tick)?.waiting);
        assert_eq!(fs::read(&pb)?, b"first");
        run(&b, Op::Preflight)?;
        assert_eq!(fs::read(&pb)?, b"second");
        fs::write(&pa, b"device a")?;
        fs::write(&pb, b"device b")?;
        run(&a, Op::Finish)?;
        let conflict = run(&b, Op::Preflight)?;
        assert!(conflict.conflict);
        assert_eq!(fs::read(&pb)?, b"device b");
        let view = run(&b, Op::Choose(conflict.stamp, None))?;
        assert_eq!(view.versions.len(), 4);
        run(&a, Op::Preflight)?;
        assert_eq!(fs::read(&pa)?, b"device b");
        let chosen = run(
            &a,
            Op::Choose(view.stamp, Some(first.versions[0].0.clone())),
        )?;
        assert_eq!(fs::read(&pa)?, b"first");
        assert_eq!(chosen.versions.len(), 5);
        assert!(chosen.recovery_folders.iter().any(|(folder, _)| {
            fs::read(folder.join("user/save")).as_deref().ok() == Some(b"device b")
        }));
        fs::write(&pb, b"late change")?;
        assert!(run(&b, Op::Choose(chosen.stamp, None)).is_err());
        let review = run(&b, Op::Sync)?;
        assert!(review.conflict);
        run(
            &b,
            Op::Choose(review.stamp, Some(chosen.versions[0].0.clone())),
        )?;
        assert_eq!(fs::read(&pb)?, b"first");
        assert_eq!(run(&a, Op::Finish)?.versions.len(), 5);
        fs::write(a.join("second"), b"another slot")?;
        run(&a, Op::Finish)?;
        run(&b, Op::Preflight)?;
        assert_eq!(fs::read(b.join("second"))?, b"another slot");
        let old = run(&a, Op::Inspect)?;
        let revision = old.versions[0].0.clone();
        fs::remove_file(a.join("second"))?;
        run(&a, Op::Finish)?;
        run(&b, Op::Preflight)?;
        assert!(!b.join("second").exists());
        fs::write(&pa, b"unrelated progress")?;
        assert!(run(&a, Op::One(old.stamp, revision.clone(), "second".into())).is_err());
        let latest = run(&a, Op::Sync)?;
        assert!(
            run(
                &a,
                Op::One(latest.stamp.clone(), revision.clone(), "../second".into())
            )
            .is_err()
        );
        let merged = run(&a, Op::One(latest.stamp, revision, "second".into()))?;
        assert!(!merged.conflict);
        assert_eq!(fs::read(&pa)?, b"unrelated progress");
        assert_eq!(fs::read(a.join("second"))?, b"another slot");
        assert_eq!(fs::read(&pb)?, b"first");
        run(&b, Op::Preflight)?;
        assert_eq!(fs::read(&pb)?, b"unrelated progress");
        assert_eq!(fs::read(b.join("second"))?, b"another slot");
        image::RgbImage::new(32, 16).save(a.join("slot.png"))?;
        let screen = run(&a, Op::Finish)?.versions[0].0.clone();
        let view = run(&b, Op::Preview(screen, "slot.png".into()))?;
        assert!(view.preview.is_some());
        assert!(!b.join("slot.png").exists());
        Ok(())
    }
}

#[cfg(test)]
mod groups {
    use super::*;
    #[test]
    #[ignore = "needs disposable testcrypt fixture"]
    fn encrypted_group_isolation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let v = Vault {
            bin: "rclone".into(),
            name: "testcrypt".into(),
        };
        let mut p = Profile {
            enabled: true,
            key: "group-fixture".into(),
            group: "format-v1".into(),
            approved_remote: v.name.clone(),
            include: vec!["**/*.sav".into()],
            exclude: vec!["**/temp.sav".into()],
            ..Default::default()
        };
        let src = home.join("a");
        let dest = home.join("b");
        fs::create_dir_all(src.join("nested"))?;
        fs::create_dir(&dest)?;
        for f in ["nested/test.sav", "nested/temp.sav", "nested/settings.ini"] {
            fs::write(src.join(f), b"slot")?
        }
        p.folders[PLATFORM] = src.display().to_string();
        sync(&p, &v, home, Op::Sync)?;
        p.folders[PLATFORM] = dest.display().to_string();
        p.group = "format-v2".into();
        sync(&p, &v, home, Op::Preflight)?;
        assert!(!dest.join("nested/test.sav").exists());
        p.group = "format-v1".into();
        sync(&p, &v, home, Op::Preflight)?;
        assert_eq!(fs::read(dest.join("nested/test.sav"))?, b"slot");
        assert!(
            !dest.join("nested/temp.sav").exists() && !dest.join("nested/settings.ini").exists()
        );
        Ok(())
    }
}
