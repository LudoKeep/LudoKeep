use super::*;
use crate::collection::{BLOCK, Kind, Snapshot};

#[test]
#[ignore = "requires disposable encrypted vault"]
fn staged_migration_to_fresh_device() -> Result<()> {
    ensure!(
        std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
        "Use isolated test vaults"
    );
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let input = home.join("library.json");
    let target = home.join("staged-v2.sqlite3");
    let source = home.join("Store");
    fs::create_dir(&source)?;
    fs::write(source.join("payload"), "synthetic")?;
    let mut db = Library {
        remote: "migrationfixture".into(),
        bin: "rclone".into(),
        ..Default::default()
    };
    let v = db.vault();
    let snap = Snapshot::pack(
        &source,
        "Test game".into(),
        Kind::Data,
        &source,
        &v,
        BLOCK,
        |_, _, _| Ok(()),
    )?;
    db.games.push(Game {
        title: snap.title.clone(),
        data: source.clone(),
        favorite: true,
        ..Default::default()
    });
    db.receipts.push(imports::Receipt {
        game_id: String::new(),
        id: snap.id()?,
        source: collection_ui::Source {
            title: snap.title.clone(),
            kind: Kind::Data,
            path: source.clone(),
            entry: source,
            remote: v.name.clone(),
        },
    });
    let mut legacy = serde_json::to_value(&db)?;
    legacy["unknown_legacy_field"] = "preserved locally".into();
    let raw = serde_json::to_vec(&legacy)?;
    fs::write(&input, &raw)?;
    run(&input, Action::Preview)?;
    assert!(!target.exists());
    run(&input, Action::Stage)?;
    let original_stage = fs::read(&target)?;
    run(&input, Action::Stage)?;
    assert_eq!(fs::read(&target)?, original_stage);
    fs::write(&input, serde_json::to_vec_pretty(&legacy)?)?;
    assert!(run(&input, Action::Stage).is_err());
    assert_eq!(fs::read(&target)?, original_stage);
    fs::write(&input, &raw)?;
    let id = inspect(&target)?.unwrap().vault;
    let sql = Connection::open(&target)?;
    assert_eq!(
        sql.query_row("SELECT original FROM legacy", [], |r| r
            .get::<_, Vec<u8>>(0))?,
        raw
    );
    let game = sql.query_row("SELECT game FROM bindings WHERE local_idx=0", [], |r| {
        r.get::<_, String>(0)
    })?;
    assert_eq!(
        sql.query_row("SELECT digest FROM legacy_components", [], |r| r
            .get::<_, String>(0))?,
        snap.id()?
    );
    drop(sql);
    let mut writer = Journal::open(&target, &id)?;
    assert_eq!(writer.pending_count()?, 3);
    assert!(transport::flush_fixture(&v, &id, &mut writer).is_err());
    let marker = home.join("identity");
    fs::write(&marker, &id)?;
    v.run(&[
        "copyto",
        "--immutable",
        marker.to_str().unwrap(),
        "migrationfixture:LudoKeep/v2/identity",
    ])?;
    assert!(transport::flush_fixture(&v, &random_id()?, &mut writer).is_err());
    assert_eq!(transport::flush_fixture(&v, &id, &mut writer)?, 3);
    assert_eq!(writer.pending_count()?, 0);
    let peer = home.join("fresh.sqlite3");
    assert_eq!(transport::pull(&v, &id, &peer)?.applied, 3);
    assert_eq!(transport::pull(&v, &id, &peer)?.applied, 0);
    let mut other = Journal::open(&peer, &id)?;
    assert_eq!(other.heads(&game)?, writer.heads(&game)?);
    other.enqueue(&game, Update::Favorite(false))?;
    assert_eq!(transport::flush_fixture(&v, &id, &mut other)?, 1);
    run(&input, Action::Pull)?;
    assert_eq!(other.heads(&game)?, writer.heads(&game)?);
    assert_eq!(fs::read(input)?, raw);
    assert_eq!(collection::list(&v)?[0].id()?, snap.id()?);
    Ok(())
}

#[test]
#[ignore = "requires disposable encrypted vault"]
fn encrypted_missing_record_at_range_boundary() -> Result<()> {
    ensure!(
        std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
        "Use isolated test vaults"
    );
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let v = Vault {
        bin: "rclone".into(),
        name: "rangefixture".into(),
    };
    let id = random_id()?;
    let root = home.join("remote");
    fs::create_dir(&root)?;
    fs::write(root.join("identity"), &id)?;
    let game = random_id()?;
    let mut source = Journal::open(&home.join("source.db"), &id)?;
    let edits = (1..=129)
        .map(|n| (game.clone(), Update::Title(format!("Version {n}"))))
        .collect::<Vec<_>>();
    source.enqueue_batch(&edits)?;
    let mut missing = None;
    let mut n = 0;
    source.flush(|key, bytes| {
        n += 1;
        let path = root
            .join(&id)
            .join("changes")
            .join(ludokeep::journal::range_path(key)?);
        fs::create_dir_all(path.parent().unwrap())?;
        if n == 127 {
            missing = Some((path, bytes.to_vec()));
        } else {
            fs::write(path, bytes)?;
        }
        Ok(bytes.to_vec())
    })?;
    let dest = "rangefixture:LudoKeep/v2";
    v.root()?;
    v.run(&["copy", "--immutable", root.to_str().unwrap(), dest])?;
    let peer = home.join("peer.db");
    let incomplete = transport::pull(&v, &id, &peer)?;
    assert_eq!((incomplete.applied, incomplete.blocked.len()), (126, 1));
    let (path, bytes) = missing.unwrap();
    fs::write(&path, bytes)?;
    let suffix = path
        .strip_prefix(&root)?
        .to_str()
        .unwrap()
        .replace('\\', "/");
    v.run(&[
        "copyto",
        "--immutable",
        path.to_str().unwrap(),
        &format!("{dest}/{suffix}"),
    ])?;
    let resumed = transport::pull(&v, &id, &peer)?;
    assert_eq!(resumed.applied, 2);
    assert!(resumed.more && resumed.blocked.is_empty());
    assert_eq!(transport::pull(&v, &id, &peer)?.applied, 1);
    assert_eq!(
        Journal::open(&peer, &id)?.heads(&game)?,
        source.heads(&game)?
    );
    Ok(())
}
