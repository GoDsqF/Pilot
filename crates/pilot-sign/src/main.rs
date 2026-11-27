//! Ключ выпусков и подпись установщика для автообновления Pilot.
//!
//! pilot-sign keygen <ключ>                     — новый ключ; печатает открытый для `update.rs`
//! pilot-sign sign <ключ> <установщик> <версия> — `update.json` рядом с установщиком
//!
//! Подписано: `pilot-update-v1\n<версия>\n<файл>\n<размер>\n<sha256>\n` — тот же текст
//! проверяет Pilot (`update::message`).

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", key] => keygen(Path::new(key)),
        ["sign", key, file, version] => sign(Path::new(key), Path::new(file), version, None),
        ["sign", key, file, version, public] => sign(Path::new(key), Path::new(file), version, Some(public)),
        _ => Err("usage: pilot-sign keygen <key> | sign <key> <installer> <version> [public-key]".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pilot-sign: {error}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(key: &Path) -> Result<(), String> {
    if key.exists() {
        return Err(format!("{} already exists", key.display()));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|error| error.to_string())?;
    if let Some(dir) = key.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    std::fs::write(key, hex(&seed)).map_err(|error| error.to_string())?;
    let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    println!("public key: {}", hex(&public));
    Ok(())
}

fn sign(key: &Path, file: &Path, version: &str, public: Option<&str>) -> Result<(), String> {
    let seed = std::fs::read_to_string(key).map_err(|error| format!("{}: {error}", key.display()))?;
    let seed: [u8; 32] = unhex(seed.trim()).and_then(|bytes| bytes.try_into().ok()).ok_or("bad key file")?;
    let key = SigningKey::from_bytes(&seed);
    if public.is_some_and(|public| hex(&key.verifying_key().to_bytes()) != public) {
        return Err("signing key does not match the updater's public key".into());
    }
    let name = file.file_name().and_then(|name| name.to_str()).ok_or("bad file name")?;
    let mut input = std::fs::File::open(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let sha256 = hex(&hasher.finalize());
    let message = format!("pilot-update-v1\n{version}\n{name}\n{size}\n{sha256}\n");
    let signature = hex(&key.sign(message.as_bytes()).to_bytes());
    let manifest = serde_json::json!({
        "version": version, "file": name, "size": size, "sha256": sha256, "signature": signature,
    });
    let out = file.with_file_name("update.json");
    std::fs::write(&out, serde_json::to_string_pretty(&manifest).unwrap()).map_err(|error| error.to_string())?;
    println!("{}: {name} {size} bytes, sha256 {sha256}", out.display());
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (text.len() % 2 == 0)
        .then(|| (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect())
        .flatten()
}
