//! Minisign Ed25519 signature verification compatible with `tauri-plugin-updater`.

use base64::Engine;
use minisign_verify::{PublicKey, Signature};

/// Verify `data` against a base64-encoded minisign signature and public key
/// matching `tauri_plugin_updater`'s verification semantics (`allow_legacy = true`).
pub fn verify_minisign(data: &[u8], signature_b64: &str, pubkey_b64: &str) -> Result<(), String> {
    let pubkey_str = decode_base64_utf8(pubkey_b64, "pubkey")?;
    let public_key =
        PublicKey::decode(&pubkey_str).map_err(|e| format!("decode minisign pubkey: {e}"))?;
    let sig_str = decode_base64_utf8(signature_b64, "signature")?;
    let signature =
        Signature::decode(&sig_str).map_err(|e| format!("decode minisign signature: {e}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| format!("minisign verification failed: {e}"))
}

fn decode_base64_utf8(input: &str, label: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(input.trim())
        .map_err(|e| format!("decode base64 {label}: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("{label} is not valid utf-8: {e}"))
}

pub fn extract_pubkey_from_tauri_conf(conf_json: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(conf_json).map_err(|e| format!("parse tauri.conf.json: {e}"))?;
    value
        .pointer("/plugins/updater/pubkey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "missing plugins.updater.pubkey in tauri.conf.json".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_pubkey_reads_tauri_conf_shape() {
        let json = r#"{"plugins":{"updater":{"pubkey":"YWJj"}}}"#;
        assert_eq!(extract_pubkey_from_tauri_conf(json).unwrap(), "YWJj");
    }

    #[test]
    fn verify_minisign_accepts_valid_and_rejects_tampered() {
        // Throwaway test-only pubkey + signature for b"dawnsight-updater-test-payload" (private key discarded).
        let pubkey = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEU3RDEyRTVCQjk1ODk2QUEKUldTcWxsaTVXeTdSNTkzRkMxTFJCNjkxMmRhd3dnTjVsbU1UTUIxWG1iRUsyNmVGaFpQeVVCZlEK";
        let sig = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTcWxsaTVXeTdSNXpOeDdSaEFmN0RJQ0hHNVVPR29tT0llcHd3aUZOV3lQWGtWQ1lreUFNT3JxSXJDY0U1QUxCcERuY01tNHM4ZVBBdkpoanl4R3hJNUxJQlQvZmRQSVFZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2NzAzMDE1CWZpbGU6ZHMtcGF5bG9hZC5iaW4KbmZ0RzRCZzNXMno1cHNydExYeDBtUWVuNkZnREdPVDdYZVJydkRNVWp2N2c5aElhSDdjcVl3eXhPWXdnNEM3RE5Jbkdrem5kYXRwNmhIMVJsdFE2Q0E9PQo=";
        let payload = b"dawnsight-updater-test-payload";
        verify_minisign(payload, sig, pubkey).unwrap();

        let mut tampered = *payload;
        tampered[0] ^= 0x01;
        assert!(verify_minisign(&tampered, sig, pubkey).is_err());
    }

    #[test]
    fn verify_minisign_rejects_corrupted_signature() {
        let pubkey = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ1RjFCNjUxQUE4MkM1RkQKUldUOXhZS3FVYmJ4MVNHN2R2b2hOd0dKUkREcW9ZR1pYT0NNdEkrelFFQmNTVXJmNFBPMExaaUYK";
        let err = verify_minisign(b"hello", "aW52YWxpZA==", pubkey).unwrap_err();
        assert!(!err.is_empty());
    }
}
