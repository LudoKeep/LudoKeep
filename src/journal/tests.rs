use super::*;
use std::process::Command;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const GAME: &str = "11111111111111111111111111111111";
const VAULT: &str = "22222222222222222222222222222222";
type Record = (String, Vec<u8>);
fn id(record: &Record) -> String {
    Key::parse(&record.0).unwrap().digest
}
fn change(device: &str, prev: Option<&Record>, parents: &[&Record], update: Update) -> Record {
    let mut refs: Vec<_> = parents.iter().map(|p| id(p)).collect();
    refs.sort();
    Change {
        schema: 1,
        vault: VAULT.into(),
        device: device.into(),
        sequence: prev.map_or(1, |p| Key::parse(&p.0).unwrap().sequence + 1),
        previous: prev.map(id),
        game: GAME.into(),
        parents: refs,
        update,
    }
    .encode()
    .unwrap()
}
fn apply(j: &mut Journal, entries: &[&Record]) -> Result<usize> {
    j.pull(entries.iter().map(|r| r.0.as_str()), |path| {
        Ok(entries.iter().find(|r| r.0 == path).unwrap().1.clone())
    })
}

#[test]
fn two_writers_converge_after_explicit_resolution() -> Result<()> {
    let first = change(B, None, &[], Update::Title("Game".into()));
    let left = change(A, None, &[&first], Update::Title("My game".into()));
    let right = change(
        B,
        Some(&first),
        &[&first],
        Update::Title("Other name".into()),
    );
    let star = change(A, Some(&left), &[], Update::Favorite(true));
    let mut mac = Journal::open(Path::new(":memory:"), VAULT)?;
    let mut pc = Journal::open(Path::new(":memory:"), VAULT)?;
    assert_eq!(apply(&mut mac, &[&star, &left, &right, &first, &left])?, 4);
    apply(&mut pc, &[&first, &right])?;
    apply(&mut pc, &[&left, &star])?;
    assert_eq!(mac.heads(GAME)?, pc.heads(GAME)?);
    assert_eq!(mac.heads(GAME)?.len(), 3);
    let resolution = change(
        A,
        Some(&star),
        &[&left, &right],
        Update::Title("Final".into()),
    );
    for j in [&mut mac, &mut pc] {
        apply(j, &[&resolution])?;
        assert_eq!(
            j.heads(GAME)?,
            vec![
                (id(&star), Update::Favorite(true)),
                (id(&resolution), Update::Title("Final".into()))
            ]
        );
    }
    Ok(())
}

#[test]
fn bad_batches_leave_no_partial_state() -> Result<()> {
    let mut j = Journal::open(Path::new(":memory:"), VAULT)?;
    let one = change(A, None, &[], Update::Title("A".into()));
    let fork = change(A, None, &[], Update::Title("B".into()));
    let two = change(A, Some(&one), &[], Update::Favorite(true));
    let three = change(A, Some(&two), &[], Update::GameData("0".repeat(64)));
    let unrelated = change(B, None, &[&one], Update::Favorite(false));
    for bad in [&three, &fork, &unrelated] {
        assert!(apply(&mut j, &[&one, bad]).is_err());
        assert_eq!(j.position(A)?, None);
        assert!(j.heads(GAME)?.is_empty());
    }
    assert!(j.pull(["../x"], |_| panic!()).is_err());
    assert!(j.pull([one.0.as_str()], |_| Ok(vec![0])).is_err());
    assert!(
        j.pull([one.0.as_str()], |_| Ok(vec![0; LIMIT + 1]))
            .is_err()
    );
    apply(&mut j, &[&one])?;
    let wrong = change(A, Some(&fork), &[], Update::Favorite(false));
    assert!(apply(&mut j, &[&wrong]).is_err());
    assert!(j.pull([fork.0.as_str()], |_| panic!()).is_err());
    assert_eq!(j.position(A)?, Some((1, id(&one))));
    assert_eq!(apply(&mut j, &[&three, &two, &one])?, 2);
    assert_eq!(j.position(A)?, Some((3, id(&three))));
    Ok(())
}

#[test]
fn restart_isolation_and_unknown_schemas() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal.db");
    let first = change(A, None, &[], Update::Favorite(true));
    apply(&mut Journal::open(&path, VAULT)?, &[&first])?;
    let mut j = Journal::open(&path, VAULT)?;
    assert_eq!(j.pull([first.0.as_str()], |_| panic!())?, 0);
    assert_eq!(j.pull([], |_| panic!())?, 0);
    assert_eq!(j.position(A)?, Some((1, id(&first))));
    let mut other = Journal::open(&path, B)?;
    assert!(apply(&mut other, &[&first]).is_err());
    assert!(other.heads(GAME)?.is_empty());
    let mut future: Change = serde_json::from_slice(&first.1)?;
    future.schema = 2;
    let bytes = serde_json::to_vec(&future)?;
    let name = first
        .0
        .replace(&id(&first), &hex::encode(Sha256::digest(&bytes)));
    let mut fresh = Journal::open(Path::new(":memory:"), VAULT)?;
    assert!(apply(&mut fresh, &[&(name, bytes)]).is_err());
    j.db.execute_batch("PRAGMA user_version=42")?;
    assert!(Journal::open(&path, VAULT).is_err());
    Ok(())
}

#[test]
#[ignore = "requires isolated rclone crypt"]
fn incremental_pull_from_encrypted_fixture() -> Result<()> {
    ensure!(
        std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
        "Use scripts/test-vaults.sh"
    );
    let dir = tempfile::tempdir()?;
    let root = format!("journalfixture:LudoKeep/v2/{VAULT}/changes");
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        let out = Command::new("rclone").args(args).output()?;
        ensure!(
            out.status.success(),
            "rclone fixture failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out.stdout)
    };
    let publish = |entry: &Record| -> Result<()> {
        let file = dir.path().join("fixture.json");
        std::fs::write(&file, &entry.1)?;
        run(&[
            "copyto",
            "--immutable",
            file.to_str().unwrap(),
            &format!("{root}/{}", range_path(&entry.0)?),
        ])?;
        Ok(())
    };
    let pull = |j: &mut Journal, expected: usize| -> Result<()> {
        let mut downloads = 0;
        let report = j.discover(
            &[A.to_string()],
            |dir| {
                Ok(
                    String::from_utf8(run(&["lsf", "--files-only", &format!("{root}/{dir}")])?)?
                        .lines()
                        .map(String::from)
                        .collect(),
                )
            },
            |key| {
                downloads += 1;
                run(&[
                    "cat",
                    "--count",
                    &(LIMIT + 1).to_string(),
                    &format!("{root}/{key}"),
                ])
            },
        )?;
        assert!(report.blocked.is_empty());
        assert_eq!((report.applied, downloads), (expected, expected));
        Ok(())
    };
    let first = change(A, None, &[], Update::Title("Fixture".into()));
    let next = change(A, Some(&first), &[], Update::Favorite(true));
    let path = dir.path().join("cache.db");
    publish(&first)?;
    pull(&mut Journal::open(&path, VAULT)?, 1)?;
    let mut j = Journal::open(&path, VAULT)?;
    pull(&mut j, 0)?;
    publish(&next)?;
    pull(&mut j, 1)?;
    let mut fresh = Journal::open(Path::new(":memory:"), VAULT)?;
    pull(&mut fresh, 2)?;
    assert_eq!(j.heads(GAME)?, fresh.heads(GAME)?);
    Ok(())
}

#[test]
fn large_catalog_warm_pull_fetches_only_one_new_edit() -> Result<()> {
    use std::collections::BTreeMap;
    let mut files = BTreeMap::new();
    let mut previous = None;
    let mut j = Journal::open(Path::new(":memory:"), VAULT)?;
    for sequence in 1..=10001 {
        let c = Change {
            schema: 1,
            vault: VAULT.into(),
            device: A.into(),
            sequence,
            previous,
            game: format!("{:032x}", if sequence == 10001 { 1 } else { sequence }),
            parents: vec![],
            update: if sequence == 10001 {
                Update::Favorite(true)
            } else {
                Update::Title(format!("Game {sequence}"))
            },
        };
        let record = c.encode()?;
        previous = Some(id(&record));
        files.insert(record.0, record.1);
        if sequence >= 10000 {
            let mut downloads = 0;
            j.pull(files.keys().map(String::as_str), |p| {
                downloads += 1;
                Ok(files[p].clone())
            })?;
            assert_eq!(downloads, if sequence == 10000 { 10000 } else { 1 });
        }
    }
    assert_eq!(j.heads(&format!("{:032x}", 1))?.len(), 2);
    Ok(())
}

#[test]
fn asset_receipts_are_durable_and_do_not_revert_remote_updates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("writer.db");
    let mut j = Journal::open(&path, VAULT)?;
    let asset = |slot, digit: &str| {
        (
            GAME.to_owned(),
            Update::Asset {
                slot,
                digest: digit.repeat(64),
            },
        )
    };
    let edits = [
        asset(Asset::Cover, "a"),
        asset(Asset::Art, "b"),
        asset(Asset::Mods, "c"),
        asset(Asset::Engine("One".into()), "d"),
        asset(Asset::Engine("Two".into()), "e"),
        asset(Asset::Runtime("shared".into()), "f"),
    ];
    assert_eq!(j.observe_assets(&edits)?, 6);
    assert_eq!(j.heads(GAME)?.len(), 6);
    drop(j);
    let mut j = Journal::open(&path, VAULT)?;
    let mut peer = Journal::open(Path::new(":memory:"), VAULT)?;
    let send = |a: &mut Journal, b: &mut Journal| -> Result<usize> {
        a.flush(|key, body| {
            b.pull([key], |_| Ok(body.to_vec()))?;
            Ok(body.to_vec())
        })
    };
    assert_eq!(send(&mut j, &mut peer)?, 6);
    assert_eq!(peer.observe_assets(&[asset(Asset::Cover, "9")])?, 0);
    assert_eq!(peer.observe_assets(&edits)?, 0);
    let remote = asset(Asset::Cover, "1");
    assert_eq!(peer.observe_assets(std::slice::from_ref(&remote))?, 1);
    assert_eq!(send(&mut peer, &mut j)?, 1);
    assert_eq!(j.observe_assets(&edits)?, 0);
    assert_eq!(j.pending_count()?, 0);
    assert!(j.heads(GAME)?.iter().any(|(_, u)| u == &remote.1));
    assert_eq!(j.observe_assets(&[asset(Asset::Cover, "2")])?, 1);
    let reviewed = j
        .heads(GAME)?
        .into_iter()
        .filter_map(|(d, u)| (u.field() == "cover").then_some(d))
        .collect::<Vec<_>>();
    assert_eq!(reviewed.len(), 2);
    j.resolve(GAME, remote.1, &reviewed)?;
    assert_eq!(j.observe_assets(&[asset(Asset::Cover, "2")])?, 0);
    assert_eq!(send(&mut j, &mut peer)?, 2);
    assert_eq!(j.heads(GAME)?, peer.heads(GAME)?);
    assert_eq!(j.heads(GAME)?.len(), 6);
    assert!(
        j.observe_assets(&[
            asset(Asset::Mods, "a"),
            asset(Asset::Runtime("/path".into()), "5")
        ])
        .is_err()
    );
    assert!(j.observe_assets(&[asset(Asset::Mods, "z")]).is_err());
    assert_eq!(j.pending_count()?, 0);
    assert_eq!(j.observe_assets(&[asset(Asset::Mods, "a")])?, 1);
    Ok(())
}
