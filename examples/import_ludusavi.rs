// Compile the upstream primary manifest into a data-only save path index.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    steam: Option<Store>,
    files: BTreeMap<String, File>,
    alias: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Store {
    id: Option<u32>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    tags: Vec<String>,
    when: Vec<When>,
}
#[derive(Deserialize)]
struct When {
    os: Option<String>,
    store: Option<String>,
}
fn main() -> Result<()> {
    let src = std::env::args()
        .nth(1)
        .context("Supply the upstream data/manifest.yaml file")?;
    let entries: BTreeMap<String, Entry> = serde_yaml_ng::from_slice(&std::fs::read(src)?)?;
    let mut ids = BTreeMap::new();
    let mut index = BTreeMap::new();
    for (name, e) in &entries {
        let mut rules = vec![];
        let mut game = e;
        for _ in 0..8 {
            if let Some(other) = game.alias.as_ref().and_then(|id| entries.get(id)) {
                game = other
            } else {
                break;
            }
        }
        if let Some(id) = game.steam.as_ref().and_then(|s| s.id).filter(|n| *n > 0) {
            ids.insert(name, id);
        }
        for (path, f) in &game.files {
            if !f.tags.iter().any(|t| t == "save")
                || !path.starts_with('<')
                || path.contains("..")
                || path.contains('\\')
            {
                continue;
            }
            let mut bits = 0u8;
            for (n, os) in ["mac", "windows", "linux"].iter().enumerate() {
                if f.when.is_empty()
                    || f.when
                        .iter()
                        .any(|w| w.store.is_none() && w.os.as_deref().is_none_or(|o| o == *os))
                {
                    bits |= 1 << n;
                }
            }
            if bits != 0 {
                rules.push((bits, path))
            }
        }
        if !rules.is_empty() {
            index.insert(name, rules);
        }
    }
    ensure!(index.len() > 1000, "Unexpected source content");
    ensure!(ids.len() > 10000, "Unexpected app ID index");
    println!("{} titles with Steam app IDs", ids.len());
    std::fs::write("catalog/steam.json", serde_json::to_vec(&ids)?)?;
    println!("{} game titles with save rules", index.len());
    std::fs::write("catalog/ludusavi.json", serde_json::to_vec(&index)?)?;
    Ok(())
}
