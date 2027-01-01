use anyhow::{Context, Result, ensure};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{fs, io::Write, path::Path};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let action = args.get(1).context("Use keygen or pack")?;
    let path = Path::new(
        args.get(2)
            .context("Supply a private key file outside the repository")?,
    );
    let parent = path.parent().context("Key path missing")?.canonicalize()?;
    ensure!(
        !parent.starts_with(std::env::current_dir()?),
        "Keep the private key outside the project"
    );
    if action == "keygen" {
        let bytes = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| anyhow::anyhow!("Key generation failed"))?;
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .create_new(true)
            .write(true)
            .open(path)?
            .write_all(bytes.as_ref())?;
    }
    let key = Ed25519KeyPair::from_pkcs8(&fs::read(path)?)
        .map_err(|_| anyhow::anyhow!("Invalid signing key"))?;
    let public = hex::encode(key.public_key().as_ref());
    println!("Public verification key {public}");
    if action == "keygen" {
        return Ok(());
    }
    ensure!(action == "pack", "Expected pack");
    let revision = args
        .get(3)
        .context("Supply an increasing revision")?
        .parse()?;
    ensure!(revision > 1, "Revision must exceed bundled version 1");
    let catalog = ludokeep::Catalog::load(
        revision,
        &fs::read_to_string("catalog/engines.toml")?,
        &fs::read("catalog/ludusavi.json")?,
        &fs::read("catalog/steam.json")?,
    )?;
    let mut encoder = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    serde_json::to_writer(&mut encoder, &catalog)?;
    let data = encoder.finish()?;
    let mut out = key.sign(&data).as_ref().to_owned();
    out.extend(data);
    ludokeep::Catalog::verify(&out, &public)?;
    let dest = Path::new(args.get(4).context("Supply a new public output folder")?);
    fs::create_dir(dest)?;
    fs::write(dest.join("catalog.lk"), out)?;
    fs::write(
        dest.join("_headers"),
        "/catalog.lk\n  Content-Type: application/octet-stream\n  Cache-Control: public, max-age=300, must-revalidate\n  X-Content-Type-Options: nosniff\n",
    )?;
    fs::copy(
        "catalog/Ludusavi-LICENSE",
        dest.join("Ludusavi-LICENSE.txt"),
    )?;
    println!(
        "Validated revision {revision}. Deploy only {}",
        dest.display()
    );
    Ok(())
}
