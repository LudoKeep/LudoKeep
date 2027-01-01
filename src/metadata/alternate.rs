use super::*;

struct Story {
    id: &'static str,
    name: &'static str,
    year: &'static str,
    description: &'static str,
}
const STORIES: [Story; 2] = [
    Story {
        id: "Q94778",
        name: "Liberty City Stories",
        year: "2005",
        description: "In 1998, Toni Cipriani returns to Liberty City. To regain his place in the Leone family, he must navigate a turf war that reaches all the way to City Hall.",
    },
    Story {
        id: "Q94640",
        name: "Vice City Stories",
        year: "2006",
        description: "Vice City, 1984. After his military career falls apart, Vic Vance teams up with his brother Lance to build a criminal empire across the city.",
    },
];
fn story(g: &Game) -> Option<&'static Story> {
    if !g.info.metadata_steam().is_empty() {
        return None;
    }
    if !g.info.wikidata.is_empty() {
        return STORIES.iter().find(|s| s.id == g.info.wikidata);
    }
    match matching::search_key(&g.title).as_str() {
        "grandtheftautolibertycitystories" | "grandtheftautolcs" | "libertycitystories" => {
            Some(&STORIES[0])
        }
        "grandtheftautovicecitystories" | "grandtheftautovcs" | "vicecitystories" => {
            Some(&STORIES[1])
        }
        _ => None,
    }
}
pub(super) fn suggestion(g: &Game) -> Option<String> {
    story(g).map(|s| format!("Grand Theft Auto: {} ({})", s.name, s.year))
}
fn console(g: &Game, cache: &Path, s: &Story) -> Found {
    let mut info = Info {
        wikidata: s.id.into(),
        matched: format!("Grand Theft Auto: {}", s.name),
        release: s.year.into(),
        description: s.description.into(),
        developer: "Rockstar Leeds, Rockstar North".into(),
        publisher: "Rockstar Games".into(),
        genres: "Action-adventure".into(),
        ..Default::default()
    };
    let fetch = |kind: &str| {
        let name = s.name.replace(' ', "%20");
        image_file(cache,&format!("https://thumbnails.libretro.com/Sony%20-%20PlayStation%202/Named_{kind}/Grand%20Theft%20Auto%20-%20{name}%20(USA).png")).ok()
    };
    let cover = g.needs_art("cover").then(|| fetch("Boxarts")).flatten();
    let art = g.needs_art("art").then(|| fetch("Snaps")).flatten();
    if g.info.screenshots.is_empty() && !g.info.cleared.contains("art") {
        for file in [art.as_ref(), fetch("Titles").as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(key) = file.file_name().and_then(|v| v.to_str()) {
                info.screenshots.push(key.into())
            }
        }
    }
    Found { info, art, cover }
}
fn parse_page(g: &Game, d: &Value) -> Result<Info> {
    let title = clean(&d["title"]);
    let base = title.strip_suffix(" (video game)").unwrap_or(&title);
    let id = clean(&d["wikibase_item"]);
    let kind = clean(&d["description"]).to_lowercase();
    ensure!(
        d["type"] == "standard"
            && kind.ends_with("video game")
            && id
                .strip_prefix('Q')
                .is_some_and(|v| v.parse::<u64>().is_ok_and(|n| n > 0))
            && if g.info.wikidata.is_empty() {
                matching::search_key(base) == matching::search_key(&g.title)
            } else {
                g.info.wikidata == id
            },
        "No exact video game match on Wikipedia"
    );
    let page = d["pageid"]
        .as_u64()
        .filter(|n| *n > 0)
        .context("Missing Wikipedia ID")?;
    let description = clean(&d["extract"]);
    ensure!(!description.is_empty(), "No game description");
    Ok(Info {
        matched: title,
        wikidata: id,
        wiki_page: page,
        description,
        release: kind
            .split_whitespace()
            .next()
            .filter(|v| v.len() == 4 && v.parse::<u16>().is_ok())
            .unwrap_or_default()
            .into(),
        ..Default::default()
    })
}
pub(super) fn lookup(g: &Game, cache: &Path) -> Result<Found> {
    ensure!(g.info.steam_id.is_empty(), "A Steam ID is already linked");
    if let Some(s) = story(g) {
        return Ok(console(g, cache, s));
    }
    let title = if g.info.wikidata.is_empty() {
        &g.title
    } else {
        &g.info.matched
    };
    let title = title.trim();
    ensure!(
        !title.is_empty()
            && title.len() <= 240
            && !title.contains(['/', '\\'])
            && !title.chars().any(char::is_control),
        "Enter a game title"
    );
    let mut error = anyhow::anyhow!("No exact Wikipedia match");
    for suffix in ["", " (video game)"] {
        let mut url = url::Url::parse("https://en.wikipedia.org/api/rest_v1/page/summary")?;
        url.path_segments_mut()
            .unwrap()
            .push(&format!("{title}{suffix}").replace(' ', "_"));
        let result = http(url.as_str(), 1 << 20).and_then(|raw| {
            let d: Value = serde_json::from_slice(&raw)?;
            let info = parse_page(g, &d)?;
            let cover = d["originalimage"]["source"]
                .as_str()
                .filter(|u| {
                    g.needs_art("cover") && u.starts_with("https://upload.wikimedia.org/wikipedia/")
                })
                .and_then(|u| image_file(cache, u).ok());
            Ok(Found {
                info,
                cover,
                art: None,
            })
        });
        match result {
            Ok(data) => return Ok(data),
            Err(e) => error = e,
        }
    }
    Err(error)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_console_matches_and_pins() {
        let mut g = Game {
            title: "GTA Vice City Stories".into(),
            ..Default::default()
        };
        assert_eq!(story(&g).unwrap().id, "Q94640");
        g.title = "GTA Vice City".into();
        assert!(story(&g).is_none());
        g.info.wikidata = "Q94778".into();
        assert_eq!(story(&g).unwrap().name, "Liberty City Stories");
        g.info.steam_id = "12110".into();
        assert!(story(&g).is_none());
    }
    #[test]
    fn reject_wrong_game_and_series() {
        let mut g = Game {
            title: "Example".into(),
            ..Default::default()
        };
        let mut page = serde_json::json!({"title":"Example (video game)","description":"2001 video game","extract":"Summary","type":"standard","wikibase_item":"Q123","pageid":100});
        assert_eq!(parse_page(&g, &page).unwrap().release, "2001");
        g.info.wikidata = "Q124".into();
        assert!(parse_page(&g, &page).is_err());
        g.info.wikidata.clear();
        page["description"] = "video game series".into();
        assert!(parse_page(&g, &page).is_err());
    }
    #[test]
    fn public_console_art() -> Result<()> {
        if std::env::var("LK_ALTERNATE_HTTP").as_deref() != Ok("yes") {
            return Ok(());
        }
        let tmp = tempfile::tempdir()?;
        for s in &STORIES {
            let mut g = Game {
                title: format!("GTA {}", s.name),
                ..Default::default()
            };
            g.info.description = "Mine".into();
            g.apply_info(lookup(&g, tmp.path())?);
            assert_eq!(g.info.description, "Mine");
            assert!(g.art.is_file() && g.cover.is_file());
            assert_eq!(g.info.screenshots.len(), 2);
        }
        let g = Game {
            title: "Super Mario 64".into(),
            ..Default::default()
        };
        let found = lookup(&g, tmp.path())?;
        assert!(found.info.wiki_page > 0 && found.cover.is_some());
        Ok(())
    }
}
