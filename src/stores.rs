//! Read installed store manifests only. Never run store commands or installers.
use super::*;
use std::collections::BTreeSet;
mod picker;
pub use picker::{Decision, Picker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Steam,
    Gog,
    Local,
}

struct Install {
    game: Game,
    source: Source,
    path: PathBuf,
    search: String,
}
impl Install {
    fn new(game: Game, source: Source) -> Self {
        let path = canonical(&game.data);
        let search = format!(
            "{} {} {}",
            game.title,
            game.data.display(),
            game.info.steam_id
        )
        .to_lowercase();
        Self {
            game,
            source,
            path,
            search,
        }
    }
}
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}
fn text(p: &Path) -> Option<String> {
    let m = p.symlink_metadata().ok()?;
    if !m.is_file() || m.len() > 2_000_000 {
        return None;
    }
    fs::read_to_string(p).ok()
}
fn fields<'a>(s: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    s.lines().filter_map(move |line| {
        let mut it = line.trim().split('"');
        it.next()?;
        if !it.next()?.eq_ignore_ascii_case(key) || !it.next()?.trim().is_empty() {
            return None;
        }
        Some(it.next()?.replace("\\\\", "\\"))
    })
}
// A valid install can still be in the middle of a Steam update. Require the
// fully-installed state alone before automatic publication of original data.
pub(crate) fn check_update(g: &Game) -> Result<()> {
    let Some(common) = g
        .primary_path()
        .parent()
        .filter(|p| p.ends_with("steamapps/common"))
    else {
        return Ok(());
    };
    let id = g
        .info
        .steam_id
        .parse::<u32>()
        .context("Confirm the Steam app ID")?;
    let apps = common.parent().context("Missing Steam library")?;
    let acf =
        text(&apps.join(format!("appmanifest_{id}.acf"))).context("Steam manifest unavailable")?;
    ensure!(
        fields(&acf, "appid").next() == Some(id.to_string())
            && fields(&acf, "installdir").next().as_deref()
                == g.primary_path().file_name().and_then(|n| n.to_str()),
        "Steam installation changed. Review the folder."
    );
    ensure!(
        fields(&acf, "StateFlags").next().as_deref() == Some("4")
            && !apps.join("downloading").join(id.to_string()).try_exists()?,
        "Waiting for Steam to finish updating"
    );
    Ok(())
}

// Steam installs this shared dependency alongside games in every library.
// Match its stable ID so localized titles and alternate folders work too.
const STEAMWORKS_COMMON_REDISTRIBUTABLES: u32 = 228_980;

fn steam(dir: &Path, out: &mut Vec<Install>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten().take(20000) {
        let p = e.path();
        let Some(id) = p
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|v| v.strip_prefix("appmanifest_"))
            .and_then(|v| v.strip_suffix(".acf"))
            .and_then(|v| v.parse::<u32>().ok())
        else {
            continue;
        };
        if id == STEAMWORKS_COMMON_REDISTRIBUTABLES {
            continue;
        }
        let Some(s) = text(&p) else { continue };
        let get = |key| fields(&s, key).next();
        let (Some(title), Some(name)) = (get("name"), get("installdir")) else {
            continue;
        };
        if get("appid") != Some(id.to_string())
            || get("StateFlags")
                .and_then(|v| v.parse::<u32>().ok())
                .is_none_or(|v| v & 4 == 0)
            || !ludokeep::relative(&name)
            || name.contains('/')
        {
            continue;
        }
        let data = dir.join("common").join(name);
        if !data.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let mut game = Game {
            data,
            title,
            ..Default::default()
        };
        game.info.steam_id = id.to_string();
        out.push(Install::new(game, Source::Steam));
    }
}
fn gog(dir: &Path, depth: u8, out: &mut Vec<Install>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children = vec![];
    for entry in entries.flatten().take(5000) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("goggame-")
            && name.ends_with(".info")
            && let Some(raw) = text(&path)
            && let Ok(json) =
                serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
            && let Some(title) = json["name"].as_str()
            && json.get("gameId").is_some()
        {
            out.push(Install::new(
                Game {
                    title: title.into(),
                    data: dir.into(),
                    ..Default::default()
                },
                Source::Gog,
            ));
            return;
        }
        if depth > 0 && entry.file_type().is_ok_and(|f| f.is_dir()) {
            children.push(path);
        }
    }
    for child in children {
        gog(&child, depth - 1, out);
    }
}
fn scan(roots: Vec<PathBuf>) -> Vec<Install> {
    let mut found = vec![];
    for root in roots {
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        let dir = if root.ends_with("steamapps") {
            root.clone()
        } else if root.ends_with("steamapps/common") {
            root.parent().unwrap().into()
        } else {
            root.join("steamapps")
        };
        if dir.is_dir() {
            steam(&dir, &mut found);
            if let Some(raw) = text(&dir.join("libraryfolders.vdf")) {
                for path in fields(&raw, "path")
                    .take(32)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                {
                    steam(&path.join("steamapps"), &mut found);
                }
            }
        }
        gog(&root, 1, &mut found);
    }
    unique(found)
}
fn unique(mut found: Vec<Install>) -> Vec<Install> {
    let mut seen = BTreeSet::new();
    found.retain(|g| !g.game.title.trim().is_empty() && seen.insert(g.path.clone()));
    found.sort_by_cached_key(|g| g.game.title.to_lowercase());
    found
}

fn discover(extra: &[PathBuf], rules: &[ludokeep::Rule]) -> (Vec<Install>, Vec<String>) {
    let mut dirs = roots();
    dirs.extend_from_slice(extra);
    let mut games = scan(dirs);
    let mut errors = vec![];
    for path in extra {
        match market::detect(path, rules) {
            Ok(items) => games.extend(items.into_iter().map(|g| Install::new(g, Source::Local))),
            Err(e) => errors.push(format!("{} · {e}", path.display())),
        }
    }
    (unique(games), errors)
}
fn roots() -> Vec<PathBuf> {
    let mut r = vec![];
    if let Some(home) = dirs::home_dir() {
        for sub in [
            "Library/Application Support/Steam",
            ".local/share/Steam",
            ".steam/steam",
            "GOG Games",
            "Applications/GOG Games",
            "Games/Heroic",
        ] {
            r.push(home.join(sub));
        }
        #[cfg(target_os = "macos")]
        {
            r.push("/Applications/GOG Galaxy/Games".into());
            let bottles = home.join("Library/Application Support/CrossOver/Bottles");
            if let Ok(entries) = fs::read_dir(bottles) {
                for e in entries.flatten().take(64) {
                    for path in [
                        "Program Files (x86)/Steam",
                        "GOG Games",
                        "Program Files (x86)/GOG Galaxy/Games",
                    ] {
                        r.push(e.path().join("drive_c").join(path));
                    }
                }
            }
        }
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(p) = std::env::var_os(var) {
            r.push(Path::new(&p).join("Steam"));
            r.push(Path::new(&p).join("GOG Galaxy/Games"));
        }
    }
    #[cfg(windows)]
    r.push("C:/GOG Games".into());
    r
}
#[cfg(test)]
#[test]
fn detect_store_installs() -> Result<()> {
    let t = tempfile::tempdir()?;
    let steam = t.path().join("Steam/steamapps");
    fs::create_dir_all(steam.join("common/Demo"))?;
    fs::write(
        steam.join("appmanifest_7.acf"),
        "\"AppState\"\n{\n\"appid\" \"7\"\n\"StateFlags\" \"4\"\n\"name\" \"Demo title\"\n\"installdir\" \"Demo\"\n}",
    )?;
    fs::write(
        steam.join("appmanifest_8.acf"),
        "\"appid\" \"8\"\n\"StateFlags\" \"4\"\n\"name\" \"Escape\"\n\"installdir\" \"..\"",
    )?;
    let gog = t.path().join("GOG/Classic");
    fs::create_dir_all(&gog)?;
    fs::write(
        gog.join("goggame-123.info"),
        r#"{"name":"Classic","gameId":"123"}"#,
    )?;
    let found = scan(vec![
        t.path().join("Steam"),
        steam.clone(),
        t.path().join("GOG"),
    ]);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].source, Source::Gog);
    assert_eq!(found[1].source, Source::Steam);
    assert_eq!(found[0].game.data, gog.canonicalize()?);
    assert_eq!(found[1].game.info.steam_id, "7");
    assert_eq!(
        found[1].game.data,
        steam.canonicalize()?.join("common/Demo")
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn skip_steamworks_in_main_and_linked_libraries() -> Result<()> {
    let t = tempfile::tempdir()?;
    let main = t.path().join("Steam/steamapps");
    let linked = t.path().join("Second");
    for (dir, id, name, folder) in [
        (
            main.clone(),
            228980,
            "Steamworks Common Redistributables",
            "Steamworks Shared",
        ),
        (
            linked.join("steamapps"),
            228980,
            "Localized dependency",
            "Shared",
        ),
        (
            linked.join("steamapps"),
            7,
            "Steamworks Adventure",
            "Adventure",
        ),
    ] {
        fs::create_dir_all(dir.join("common").join(folder))?;
        fs::write(
            dir.join(format!("appmanifest_{id}.acf")),
            format!(
                r#""appid" "{id}"
"StateFlags" "4"
"name" "{name}"
"installdir" "{folder}""#
            ),
        )?;
    }
    fs::write(
        main.join("libraryfolders.vdf"),
        format!(r#""path" "{}""#, linked.display()),
    )?;
    let found = scan(vec![main.join("common")]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].game.info.steam_id, "7");
    Ok(())
}
