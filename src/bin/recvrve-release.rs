//! The release tool: makes the update signing key and signs releases (see RELEASING.md).
//!
//!   cargo run --bin recvrve-release -- keygen
//!       Makes a key pair: writes the public key to installer/update-public-key.txt (built
//!       into the app) and prints the private key, for the RECVRVE_SIGNING_KEY secret.
//!
//!   cargo run --bin recvrve-release -- sign --setup <setup.exe> --version <0.3.0>
//!       --url <download address> [--notes-file <notes.md>] [--min-version <0.3.0>]
//!       --out <latest.json>
//!       Writes the signed manifest of a release. The private key comes from the
//!       RECVRVE_SIGNING_KEY environment variable and must match the public key file.
//!
//!   cargo run --bin recvrve-release -- verify --manifest <latest.json> [--setup <setup.exe>]
//!       Checks a manifest (and a setup) against the public key file.

#[path = "../update_format.rs"]
#[allow(dead_code)]
mod update_format;

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

use update_format::Manifest;

const PUBLIC_KEY_FILE: &str = "installer/update-public-key.txt";
const KEY_VAR: &str = "RECVRVE_SIGNING_KEY";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("sign") => options(&args[1..]).and_then(|o| sign(&o)),
        Some("verify") => options(&args[1..]).and_then(|o| verify(&o)),
        _ => {
            Err("usage: recvrve-release keygen | sign ... | verify ... (see the file's top)".into())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--name value` pairs.
fn options(args: &[String]) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    let mut it = args.iter();
    while let Some(name) = it.next() {
        let name = name
            .strip_prefix("--")
            .ok_or_else(|| format!("expected --option, got {name:?}"))?;
        let value = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
        out.insert(name.to_string(), value.clone());
    }
    Ok(out)
}

fn need<'a>(o: &'a HashMap<String, String>, name: &str) -> Result<&'a str, String> {
    o.get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("--{name} is missing"))
}

fn public_key_file() -> Result<String, String> {
    let key = std::fs::read_to_string(PUBLIC_KEY_FILE)
        .map_err(|e| format!("{PUBLIC_KEY_FILE}: {e} (run this from the repository root)"))?;
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err(format!("{PUBLIC_KEY_FILE} is empty: run `keygen` first"));
    }
    Ok(key)
}

fn keygen(args: &[String]) -> Result<(), String> {
    let force = args.iter().any(|a| a == "--force");
    let existing = std::fs::read_to_string(PUBLIC_KEY_FILE).unwrap_or_default();
    if !existing.trim().is_empty() && !force {
        return Err(format!(
            "{PUBLIC_KEY_FILE} already has a key. A new key means installed copies stop \
             accepting updates signed with it; pass --force if that's really what you want."
        ));
    }
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| "could not make a key".to_string())?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| "bad key".to_string())?;
    let public = STANDARD.encode(pair.public_key().as_ref());
    std::fs::write(PUBLIC_KEY_FILE, format!("{public}\n"))
        .map_err(|e| format!("{PUBLIC_KEY_FILE}: {e}"))?;
    eprintln!("Wrote the public key to {PUBLIC_KEY_FILE}: commit it.");
    eprintln!();
    eprintln!("The private key is below. Add it as the GitHub secret {KEY_VAR}, keep a copy");
    eprintln!("somewhere safe (a password manager), and don't commit or share it:");
    eprintln!();
    println!("{}", STANDARD.encode(pkcs8.as_ref()));
    Ok(())
}

fn sign(o: &HashMap<String, String>) -> Result<(), String> {
    let private = std::env::var(KEY_VAR).map_err(|_| format!("{KEY_VAR} is not set"))?;
    let pkcs8 = STANDARD
        .decode(private.trim())
        .map_err(|_| format!("{KEY_VAR} is not base64"))?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8)
        .map_err(|_| format!("{KEY_VAR} is not an Ed25519 key"))?;
    // A key that doesn't match the app's would make every installed copy refuse the
    // update: stop here instead.
    let public = public_key_file()?;
    if STANDARD.encode(pair.public_key().as_ref()) != public {
        return Err(format!("{KEY_VAR} doesn't match {PUBLIC_KEY_FILE}"));
    }
    let setup = need(o, "setup")?;
    let (size, sha256) = hash_file(Path::new(setup))?;
    let notes = match o.get("notes-file") {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?,
        None => String::new(),
    };
    let mut manifest = Manifest {
        version: need(o, "version")?.trim_start_matches('v').to_string(),
        url: need(o, "url")?.to_string(),
        sha256,
        size,
        notes: notes.trim().to_string(),
        min_version: o.get("min-version").cloned(),
        signature: String::new(),
    };
    update_format::sign(&mut manifest, &pkcs8)?;
    update_format::verify(&manifest, &public)?;
    let out = need(o, "out")?;
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    std::fs::write(out, json + "\n").map_err(|e| format!("{out}: {e}"))?;
    eprintln!(
        "Signed {} ({} bytes) as version {}.",
        setup, size, manifest.version
    );
    Ok(())
}

fn verify(o: &HashMap<String, String>) -> Result<(), String> {
    let path = need(o, "manifest")?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let manifest: Manifest = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    update_format::verify(&manifest, &public_key_file()?)?;
    if let Some(setup) = o.get("setup") {
        let (size, sha256) = hash_file(Path::new(setup))?;
        if size != manifest.size || sha256 != manifest.sha256 {
            return Err(format!("{setup} is not the setup {path} describes"));
        }
    }
    eprintln!(
        "{path} is a good manifest for version {}.",
        manifest.version
    );
    Ok(())
}

fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buf[..n]);
    }
    Ok((size, update_format::hex(hash.finish().as_ref())))
}
