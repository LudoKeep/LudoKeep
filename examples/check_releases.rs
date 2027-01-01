//! Compare the catalog to public GitHub release metadata without executing assets.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, time::Duration};
#[derive(Deserialize)]
struct Page {
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}
fn main() -> Result<()> {
    let catalog = ludokeep::Catalog::bundled()?;
    let mut pages = BTreeMap::new();
    let client = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    let mut count = 0;
    for r in catalog.rules.release {
        let relative = r
            .source
            .strip_prefix("https://github.com/")
            .context("Expected a public release URL")?;
        let (repo, tag) = relative
            .split_once("/releases/tag/")
            .context("Missing tag")?;
        ensure!(repo.split('/').count() == 2, "Expected owner/project");
        let api = format!("https://api.github.com/repos/{repo}/releases/tags/{tag}");
        if !pages.contains_key(&api) {
            let page: Page = serde_json::from_reader(
                client
                    .get(&api)
                    .set("User-Agent", "LudoKeep-catalog-review")
                    .call()?
                    .into_reader(),
            )?;
            ensure!(!page.draft && !page.prerelease, "Expected a stable release");
            pages.insert(api.clone(), page);
        }
        let asset = pages[&api]
            .assets
            .iter()
            .find(|a| a.browser_download_url == r.url)
            .with_context(|| format!("Missing asset {}", r.url))?;
        ensure!(
            asset.size == r.size && asset.digest.as_ref() == Some(&format!("sha256:{}", r.sha256)),
            "Digest or size mismatch for {}",
            r.url
        );
        count += 1;
    }
    ensure!(count > 0, "Empty release list");
    println!(
        "Matched {count} platform entries across {} upstream releases.",
        pages.len()
    );
    Ok(())
}
