use super::*;
use age::secrecy::SecretString;
use std::io::{Read, Write};
const LIMIT: u64 = 16 * 1024 * 1024;
fn decrypt(raw: &[u8], password: SecretString) -> Result<Vec<u8>> {
    let decoder = age::Decryptor::new(raw)?;
    let mut identity = age::scrypt::Identity::new(password);
    identity.set_max_work_factor(20);
    let mut bytes = vec![];
    decoder
        .decrypt(std::iter::once(&identity as _))?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= LIMIT,
        "Invalid key kit size"
    );
    Ok(bytes)
}
pub fn process(input: &Path, output: &Path, password: String, export: bool) -> Result<()> {
    ensure!(
        input.is_absolute()
            && output.is_absolute()
            && input.symlink_metadata()?.is_file()
            && !output.try_exists()?,
        "Choose a regular input file and a new output path."
    );
    let mut bytes = vec![];
    fs::File::open(input)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= LIMIT,
        "Choose a file under 16 MiB"
    );
    ensure!(
        password.chars().count() >= 14,
        "Use a unique passphrase of at least 14 characters."
    );
    let pass = SecretString::from(password);
    let result = if export {
        let mut encrypted = vec![];
        let mut writer =
            age::Encryptor::with_user_passphrase(pass.clone()).wrap_output(&mut encrypted)?;
        writer.write_all(&bytes)?;
        writer.finish()?;
        ensure!(
            encrypted.len() as u64 <= LIMIT && decrypt(&encrypted, pass)? == bytes,
            "Kit verification failed"
        );
        encrypted
    } else {
        decrypt(&bytes, pass)
            .map_err(|_| anyhow::anyhow!("Wrong passphrase or damaged key kit."))?
    };
    let mut tmp =
        tempfile::NamedTempFile::new_in(output.parent().context("Choose a destination")?)?;
    tmp.write_all(&result)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(output)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "disposable config only"]
    fn kit_restores_remote_credentials() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable config required"
        );
        let path = PathBuf::from(std::env::var("RCLONE_CONFIG")?);
        let tmp = tempfile::tempdir()?;
        let kit = tmp.path().join("test.age");
        let output = tmp.path().join("recovered.conf");
        let pass = "fixture passphrase only";
        process(&path, &kit, pass.into(), true)?;
        assert!(!String::from_utf8_lossy(&fs::read(&kit)?).contains("primaryfixture"));
        assert!(process(&kit, &output, "wrong passphrase!".into(), false).is_err());
        assert!(!output.exists());
        process(&kit, &output, pass.into(), false)?;
        assert!(fs::read(&path)? == fs::read(&output)?);
        assert!(process(&kit, &output, pass.into(), false).is_err());
        let result = Command::new("rclone")
            .arg("--config")
            .arg(output)
            .args(["listremotes", "--json"])
            .output()?;
        ensure!(
            result.status.success() && String::from_utf8(result.stdout)?.contains("replicafixture"),
            "Recovered config unreadable"
        );
        Ok(())
    }
}
