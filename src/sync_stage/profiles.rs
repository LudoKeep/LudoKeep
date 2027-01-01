//! The first library keeps its original writer database. Additional rclone
//! aliases have separate databases beside it. The filename is a lookup hint:
//! the recorded alias and immutable cloud identity remain authoritative.
use super::*;

pub(super) const FILE: &str = "staged-v2.sqlite3";
fn secondary(source: &Path, remote: &str) -> Result<PathBuf> {
    let digest = vault::digest(remote.as_bytes())?;
    Ok(source.with_file_name(format!("staged-v2-{digest}.sqlite3")))
}

pub(super) fn path(source: &Path, remote: &str) -> Result<PathBuf> {
    let first = source.with_file_name(FILE);
    let second = secondary(source, remote)?;
    let original = inspect(&first)?;
    if let Some(other) = inspect(&second)? {
        ensure!(other.remote == remote, "Mismatched local storage profile");
        ensure!(
            original
                .as_ref()
                .is_none_or(|s| s.remote != remote && s.vault != other.vault),
            "Duplicate storage profile. Review the local writer databases."
        );
        return Ok(second);
    }
    if original.is_none_or(|s| s.remote == remote) {
        Ok(first)
    } else {
        Ok(second)
    }
}

// A renamed or repointed alias must not adopt another writer, even if its
// catalog contains identical titles. Run this before joining or switching.
pub(super) fn check_identity(target: &Path, expected: &str) -> Result<()> {
    let parent = target.parent().context("Missing profile directory")?;
    // The initial connection can precede creation of the app directory.
    if !parent.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.path() == target {
            continue;
        }
        let file = entry.file_name();
        let Some(name) = file.to_str() else { continue };
        if name != FILE
            && !name
                .strip_prefix("staged-v2-")
                .and_then(|s| s.strip_suffix(".sqlite3"))
                .is_some_and(collection::hash)
        {
            continue;
        }
        if let Some(s) = inspect(&entry.path())? {
            ensure!(
                s.vault != expected,
                "This encrypted library already has a profile under {}. Select that source to retain its pending edits.",
                s.remote
            );
        }
    }
    Ok(())
}

pub(crate) fn verify_profile(source: &Path, v: &Vault) -> Result<Option<String>> {
    let target = path(source, &v.name)?;
    let identity = transport::identity(v)?;
    if let Some(id) = &identity {
        if let Some(existing) = inspect(&target)? {
            ensure!(
                existing.vault == *id,
                "Storage identity changed. Original profile and pending edits preserved."
            );
        }
        check_identity(&target, id)?;
    } else {
        ensure!(
            live::active(&target, &v.name)?.is_none(),
            "The active source is missing its library identity."
        );
    }
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_routing_preserves_the_first_writer_and_isolates_aliases() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("library.json");
        let raw = b"{}";
        fs::write(&source, raw)?;
        let make = |remote: &str| -> Result<(PathBuf, String)> {
            let p = path(&source, remote)?;
            let s = Stage {
                vault: random_id()?,
                remote: remote.into(),
                source: vault::digest(&raw[..])?,
                inventory: String::new(),
            };
            stage(&source, &p, &s, raw, &migration::Plan::default(), &[])?;
            let sql = Connection::open(&p)?;
            sql.execute_batch(
                "CREATE TABLE activated(id INTEGER PRIMARY KEY,vault TEXT NOT NULL)",
            )?;
            sql.execute("INSERT INTO activated VALUES(1,?)", [&s.vault])?;
            Ok((p, s.vault))
        };
        let (first, id) = make("first")?;
        assert_eq!(first, source.with_file_name(FILE));
        let game = random_id()?;
        Journal::open(&first, &id)?.enqueue(&game, Update::Favorite(true))?;
        let before = fs::read(&first)?;
        let (second, other) = make("second")?;
        assert_ne!(first, second);
        assert_eq!(second.parent(), first.parent());
        assert_eq!(path(&source, "../escaping")?.parent(), first.parent());
        assert_eq!(Live::new(&source, "first").vault.as_ref(), Some(&id));
        assert_eq!(Live::new(&source, "second").vault.as_ref(), Some(&other));
        assert!(Live::new(&source, "unconnected").vault.is_none());
        assert!(check_identity(&second, &id).is_err());
        assert!(check_identity(&first, &other).is_err());
        assert!(check_identity(&first, &id).is_ok());
        assert!(check_identity(&second, &other).is_ok());
        let guard = live::lock(&first)?;
        assert!(live::lock(&second).is_err());
        drop(guard);
        let mut j = Journal::open(&second, &other)?;
        assert!(j.heads(&game)?.is_empty());
        j.enqueue(&game, Update::Favorite(false))?;
        assert_eq!(j.pending_count()?, 1);
        assert_eq!(fs::read(&first)?, before);
        assert_eq!(Journal::open(&first, &id)?.pending_count()?, 1);
        assert!(matches!(
            Journal::open(&first, &id)?.heads(&game)?.as_slice(),
            [(_, Update::Favorite(true))]
        ));
        let copied = secondary(&source, "renamed")?;
        fs::copy(&second, &copied)?;
        assert!(path(&source, "renamed").is_err());
        Ok(())
    }
}
