//! The update manifest (`latest.json`) and its signature, shared by the app (see
//! update.rs) and the signing tool (src/bin/recvrve-release.rs).
//!
//! A release publishes the setup program and a manifest naming its version, size and
//! SHA-256. The manifest is signed with an Ed25519 key that only the release workflow
//! holds; the app has the public key built in (installer/update-public-key.txt) and
//! installs nothing whose manifest doesn't verify, or whose download doesn't match it. So
//! the files can be hosted anywhere.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// The largest setup program the app downloads.
pub const MAX_SETUP_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The version the setup installs ("0.3.0").
    pub version: String,
    /// Where the setup program is downloaded from.
    pub url: String,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
    pub size: u64,
    /// What changed, shown before installing.
    #[serde(default)]
    pub notes: String,
    /// Copies older than this can't play versus until they update (for when the versus
    /// server changes in a way older copies can't follow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    /// Ed25519 signature of [`signed_message`], base64.
    pub signature: String,
}

/// What the signature covers: everything but the download address, which only has to
/// deliver a file with this hash.
pub fn signed_message(m: &Manifest) -> Vec<u8> {
    format!(
        "recvrve-update/1\n{}\n{}\n{}\n{}\n{}",
        m.version,
        m.size,
        m.sha256,
        m.min_version.as_deref().unwrap_or(""),
        m.notes
    )
    .into_bytes()
}

/// Signs `m` with a PKCS#8 Ed25519 key (as the signing tool makes it).
#[cfg_attr(not(test), allow(dead_code))] // Only the signing tool signs.
pub fn sign(m: &mut Manifest, pkcs8: &[u8]) -> Result<(), String> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| "not an Ed25519 key".to_string())?;
    m.signature = STANDARD.encode(pair.sign(&signed_message(m)).as_ref());
    Ok(())
}

/// Checks `m`'s signature against `public_key` (32 bytes, base64) and that its fields
/// make sense.
pub fn verify(m: &Manifest, public_key: &str) -> Result<(), String> {
    let key = STANDARD
        .decode(public_key.trim())
        .map_err(|_| "The built-in update key is not base64.".to_string())?;
    if key.len() != 32 {
        return Err("The built-in update key is not an Ed25519 key.".into());
    }
    let signature = STANDARD
        .decode(m.signature.trim())
        .map_err(|_| "The update's signature is not base64.".to_string())?;
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(&signed_message(m), &signature)
        .map_err(|_| "The update's signature doesn't match: not installing it.".to_string())?;
    if parse_version(&m.version).is_none() {
        return Err(format!("The update has a bad version {:?}.", m.version));
    }
    if m.min_version
        .as_deref()
        .is_some_and(|v| parse_version(v).is_none())
    {
        return Err("The update has a bad minimum version.".into());
    }
    if m.sha256.len() != 64
        || !m
            .sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("The update has a bad checksum.".into());
    }
    if m.size == 0 || m.size > MAX_SETUP_BYTES {
        return Err("The update has a bad size.".into());
    }
    Ok(())
}

/// "0.3.0" (or "v0.3.0") as numbers; at most four parts, digits only.
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let parts: Option<Vec<u64>> = v
        .split('.')
        .map(|p| {
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse().ok()
            }
        })
        .collect();
    parts.filter(|p| !p.is_empty() && p.len() <= 4)
}

/// Whether version `a` is newer than `b` ("0.10.0" is newer than "0.9.1"; "1.0" equals
/// "1.0.0"). Unreadable versions are never newer.
pub fn is_newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(mut a), Some(mut b)) => {
            let n = a.len().max(b.len());
            a.resize(n, 0);
            b.resize(n, 0);
            a > b
        }
        _ => false,
    }
}

/// SHA-256 as lowercase hex.
pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::KeyPair;

    fn keys() -> (Vec<u8>, String) {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public = STANDARD.encode(pair.public_key().as_ref());
        (pkcs8.as_ref().to_vec(), public)
    }

    fn manifest() -> Manifest {
        Manifest {
            version: "0.3.0".into(),
            url: "https://example.com/setup.exe".into(),
            sha256: "ab".repeat(32),
            size: 1234,
            notes: "Rename tabs\nTake back further".into(),
            min_version: None,
            signature: String::new(),
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(is_newer("v0.2.2", "0.2.1"));
        assert!(!is_newer("0.2.1", "0.2.1"));
        assert!(!is_newer("1.0", "1.0.0"));
        assert!(is_newer("1.0.0.1", "1.0"));
        assert!(!is_newer("0.2.0", "0.2.1"));
        for bad in [
            "",
            "1..2",
            "1.2.x",
            "1.2.3.4.5",
            "-1",
            "1.2.3-beta",
            "9999999999",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
            assert!(!is_newer(bad, "0.0.1"), "{bad}");
        }
    }

    #[test]
    fn signed_manifests_verify_and_changed_ones_dont() {
        let (private, public) = keys();
        let mut m = manifest();
        sign(&mut m, &private).unwrap();
        assert_eq!(verify(&m, &public), Ok(()));
        // It survives a trip through JSON, and the address may change.
        let mut back: Manifest = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        back.url = "https://mirror.example.com/setup.exe".into();
        assert_eq!(verify(&back, &public), Ok(()));
        // Anything else signed may not.
        for change in [
            |m: &mut Manifest| m.version = "0.3.1".into(),
            |m: &mut Manifest| m.size += 1,
            |m: &mut Manifest| m.sha256 = "cd".repeat(32),
            |m: &mut Manifest| m.notes.push('!'),
            |m: &mut Manifest| m.min_version = Some("0.3.0".into()),
        ] {
            let mut bad = m.clone();
            change(&mut bad);
            assert!(verify(&bad, &public).is_err());
        }
        // Another key's signature doesn't count.
        let (_, other) = keys();
        assert!(verify(&m, &other).is_err());
        assert!(verify(&m, "").is_err());
        assert!(verify(&m, "not base64!").is_err());
    }

    #[test]
    fn well_signed_nonsense_is_still_refused() {
        let (private, public) = keys();
        for change in [
            |m: &mut Manifest| m.version = "latest".into(),
            |m: &mut Manifest| m.sha256 = "AB".repeat(32),
            |m: &mut Manifest| m.size = 0,
            |m: &mut Manifest| m.size = MAX_SETUP_BYTES + 1,
            |m: &mut Manifest| m.min_version = Some("soon".into()),
        ] {
            let mut m = manifest();
            change(&mut m);
            sign(&mut m, &private).unwrap();
            assert!(verify(&m, &public).is_err(), "{m:?}");
        }
    }
}
