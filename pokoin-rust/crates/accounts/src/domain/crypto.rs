//! Wallet signature verification (EIP-191 `personal_sign`) and address rules.
//!
//! The Node handlers called `ethers.verifyMessage(message, signature)` and
//! compared the recovered address to the submitted one. This is that
//! computation natively: keccak256 of the EIP-191 framed message, secp256k1
//! public-key recovery, then the last 20 bytes of keccak256 of the uncompressed
//! key as the address.

use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};
use sha3::{Digest, Keccak256};

/// `^0x[a-f0-9]{40}$` — the normalized (lowercase) address the Node code stores.
pub fn normalize_address(address: &str) -> Option<String> {
    let normalized = address.trim().to_ascii_lowercase();
    if is_normalized_address(&normalized) {
        Some(normalized)
    } else {
        None
    }
}

pub fn is_normalized_address(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("0x") else {
        return false;
    };
    hex.len() == 40 && hex.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// `^0x[a-fA-F0-9]+$` — the looser check the Node handlers applied first.
pub fn is_signature_shaped(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("0x") else {
        return false;
    };
    !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `0x` + 130 hex characters (r ‖ s ‖ v).
pub fn is_full_signature(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("0x") else {
        return false;
    };
    hex.len() == 130 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, thiserror::Error)]
pub enum WalletSignatureError {
    #[error("signature is not 65 bytes of hex")]
    Malformed,
    #[error("signature recovery failed")]
    Recovery,
    #[error("signature recovery id is out of range")]
    RecoveryId,
}

fn keccak256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// The EIP-191 `personal_sign` digest:
/// `keccak256("\x19Ethereum Signed Message:\n" + decimal_len + message)`.
pub fn personal_sign_digest(message: &str) -> [u8; 32] {
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
    let mut buffer = Vec::with_capacity(prefix.len() + message.len());
    buffer.extend_from_slice(prefix.as_bytes());
    buffer.extend_from_slice(message.as_bytes());
    keccak256(&buffer)
}

/// Recover the lowercase checksum-free address that produced `signature` over
/// `message`. Mirrors `ethers.verifyMessage(...).toLowerCase()`.
pub fn recover_address(message: &str, signature: &str) -> Result<String, WalletSignatureError> {
    let hex = signature
        .trim()
        .strip_prefix("0x")
        .ok_or(WalletSignatureError::Malformed)?;
    if hex.len() != 130 {
        return Err(WalletSignatureError::Malformed);
    }
    let bytes = hex::decode(hex).map_err(|_| WalletSignatureError::Malformed)?;

    let signature = Signature::from_slice(&bytes[..64]).map_err(|_| WalletSignatureError::Malformed)?;
    let raw_v = bytes[64];
    // ethers accepts 27/28 (and 0/1); normalize both conventions.
    let recovery_id = match raw_v {
        27 | 28 => raw_v - 27,
        0 | 1 => raw_v,
        2 | 3 => raw_v,
        _ => return Err(WalletSignatureError::RecoveryId),
    };
    let recovery_id =
        RecoveryId::from_byte(recovery_id).ok_or(WalletSignatureError::RecoveryId)?;

    let digest = personal_sign_digest(message);
    let verifying_key = VerifyingKey::recover_from_prehash(&digest, &signature, recovery_id)
        .map_err(|_| WalletSignatureError::Recovery)?;

    let encoded = verifying_key.to_encoded_point(false);
    let public_key = encoded.as_bytes();
    // `to_encoded_point(false)` is 0x04 ‖ X ‖ Y.
    if public_key.len() != 65 {
        return Err(WalletSignatureError::Recovery);
    }
    let hash = keccak256(&public_key[1..]);
    Ok(format!("0x{}", hex::encode(&hash[12..])))
}

/// `ethers.verifyMessage(...).toLowerCase() === normalizedAddress`.
pub fn signature_matches_address(
    message: &str,
    signature: &str,
    address: &str,
) -> Result<bool, WalletSignatureError> {
    Ok(recover_address(message, signature)? == address)
}

/// The exact sign-in message the Node `wallet-auth-nonce` handler builds.
pub fn wallet_sign_in_message(address: &str, nonce: &str, issued_at: &str) -> String {
    [
        "Sign in to Pokoin",
        "",
        &format!("Wallet: {address}"),
        &format!("Nonce: {nonce}"),
        &format!("Issued At: {issued_at}"),
        "Domain: pokoin.com",
    ]
    .join("\n")
}

/// A 128-bit hex nonce, like Node `crypto.randomBytes(16).toString('hex')`.
pub fn random_nonce() -> String {
    let bytes: [u8; 16] = rand::random();
    hex::encode(bytes)
}

/// A 192-bit hex session id, like Node `crypto.randomBytes(24).toString('hex')`.
pub fn random_session_id() -> String {
    let bytes: [u8; 24] = rand::random();
    hex::encode(bytes)
}

/// `^[a-f0-9]{48}$` — the wallet link session id shape.
pub fn is_session_id(value: &str) -> bool {
    value.len() == 48 && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
