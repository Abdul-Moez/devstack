//! Password-protected transfer between Windows accounts or computers.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::num::NonZeroU32;

const FORMAT: &str = "devstack-secrets-v1";
const FILE: &str = "secrets.transfer.json";

fn key(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey> {
    ensure!(password.chars().count() >= 12, "Use a transfer passphrase of at least 12 characters");
    let mut bytes = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut bytes,
    );
    let raw = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes)
        .map_err(|_| anyhow::anyhow!("Cannot initialize encryption"))?;
    Ok(aead::LessSafeKey::new(raw))
}

fn seal(values: &Value, password: &str) -> Result<String> {
    let mut params = [0; 28];
    SystemRandom::new().fill(&mut params).map_err(|_| anyhow::anyhow!("Cannot generate salt and nonce"))?;
    let nonce = aead::Nonce::try_assume_unique_for_key(&params[16..]).expect("12-byte nonce");
    let mut data = serde_json::to_vec(values)?;
    key(password, &params[..16])?
        .seal_in_place_append_tag(nonce, aead::Aad::from(FORMAT), &mut data)
        .map_err(|_| anyhow::anyhow!("Credential export failed"))?;
    Ok(json!({(FORMAT): STANDARD.encode([params.as_slice(), &data].concat())}).to_string())
}

fn unseal(text: &str, password: &str) -> Result<Value> {
    let doc: Value = serde_json::from_str(text)?;
    let mut data = STANDARD.decode(doc[FORMAT].as_str().context("Unknown transfer file format")?)?;
    ensure!(data.len() >= 28 + aead::AES_256_GCM.tag_len(), "Truncated transfer file");
    let (params, body) = data.split_at_mut(28);
    let nonce = aead::Nonce::try_assume_unique_for_key(&params[16..]).expect("12-byte nonce");
    let plain = key(password, &params[..16])?
        .open_in_place(nonce, aead::Aad::from(FORMAT), body)
        .map_err(|_| anyhow::anyhow!("Incorrect passphrase or damaged transfer file"))?;
    let values: Value = serde_json::from_slice(plain)?;
    ensure!(values.is_object() && values.get(MARKER).is_none() && values.get(LOCAL).is_none(), "Invalid secret fields");
    Ok(values)
}

pub fn export(usr: &Path, password: &str) -> Result<()> {
    let file = usr.join(FILE);
    let _lock = write_lock(&file)?;
    ensure!(!file.try_exists()?, "Move the previous {} before exporting again", file.display());
    let source = usr.join("secrets.json");
    let _lock_source = write_lock(&source)?;
    ensure!(source.is_file(), "No saved credentials to export");
    let values = read(&source)?.values;
    let data = seal(&values, password)?;
    ensure!(unseal(&data, password)? == values, "Export verification failed");
    write_private(&file, &data)?;
    Ok(())
}

pub fn import(usr: &Path, password: &str) -> Result<()> {
    let dest = usr.join("secrets.json");
    let _lock = write_lock(&dest)?;
    ensure!(
        !dest.try_exists()?,
        "Move the existing {} to a safe place first. Import never overwrites credentials.",
        dest.display()
    );
    let values = unseal(&std::fs::read_to_string(usr.join(FILE))?, password)?;
    write_local(&dest, &values)
}

#[test]
fn portable_archive_authenticates_the_password_and_contents() {
    let values = json!({"mysql_root_password":"example only","ngrok_authtoken":"fake"});
    let pass = "sample transfer passphrase";
    let text = seal(&values, pass).unwrap();
    assert!(!text.contains("example only"));
    assert_eq!(unseal(&text, pass).unwrap(), values);
    assert!(unseal(&text, "incorrect password").is_err());
    let mut doc: Value = serde_json::from_str(&text).unwrap();
    let mut data = STANDARD.decode(doc[FORMAT].as_str().unwrap()).unwrap();
    data[30] ^= 1;
    doc[FORMAT] = json!(STANDARD.encode(data));
    assert!(unseal(&doc.to_string(), pass).is_err());
    assert!(unseal("{}", "").is_err());
}
