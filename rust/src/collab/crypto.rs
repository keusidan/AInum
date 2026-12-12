//! Tokens, ids, fingerprints and Ed25519 request signing for the collaboration protocol.
//!
//! Everything here is specified in `spec/collab/README.md` and pinned by `spec/collab/vectors/*.json`.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Prefix of every grant token. Lets log scrubbers and secret scanners find a token.
pub const TOKEN_PREFIX: &str = "agt_";
/// Number of random bytes in a grant token (256 bits).
pub const TOKEN_BYTES: usize = 32;
/// First line of every signature base string.
pub const SIGNATURE_VERSION_LINE: &str = "AINUM-SIG-V1";
pub const HEADER_TIMESTAMP: &str = "X-Ainum-Timestamp";
pub const HEADER_NONCE: &str = "X-Ainum-Nonce";
pub const HEADER_SIGNATURE: &str = "X-Ainum-Signature";
/// Owner requests name the owner in this header (the signature subject is `owner:<id>`).
pub const HEADER_OWNER: &str = "X-Ainum-Owner";
/// Characters of a pairing code, without `0 O 1 I`.
pub const PAIRING_ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn b64url_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Strict decoding: URL-safe alphabet, no padding.
pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}

/// Cryptographically secure random bytes from the operating system.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).expect("the operating system has no random number source");
    buf
}

/// A new grant token: `agt_` + base64url(32 random bytes), 47 characters.
pub fn new_token() -> String {
    format!("{TOKEN_PREFIX}{}", b64url_encode(&random_bytes::<TOKEN_BYTES>()))
}

pub fn token_from_bytes(bytes: &[u8; TOKEN_BYTES]) -> String {
    format!("{TOKEN_PREFIX}{}", b64url_encode(bytes))
}

/// The only form in which a token is stored: lower-case hex SHA-256 of the token text (UTF-8).
pub fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Whether `text` has the shape of a grant token.
pub fn looks_like_token(text: &str) -> bool {
    match text.strip_prefix(TOKEN_PREFIX) {
        Some(rest) => rest.len() == 43 && rest.bytes().all(is_b64url_byte),
        None => false,
    }
}

fn is_b64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// `text` with every grant token replaced by `agt_[redacted]` and every `Bearer <value>` by `Bearer [redacted]`.
/// For anything that might end up in a log line.
pub fn redact_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        if let Some(after) = rest.strip_prefix(TOKEN_PREFIX) {
            let n = after.bytes().take_while(|b| is_b64url_byte(*b)).count();
            if n >= 8 {
                out.push_str("agt_[redacted]");
                i += TOKEN_PREFIX.len() + n;
                continue;
            }
        }
        if rest.len() >= 7 && rest.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
            let n = rest[7..].bytes().take_while(|b| !b.is_ascii_whitespace() && *b != b'"' && *b != b'\'').count();
            if n > 0 {
                out.push_str(&rest[..7]);
                out.push_str("[redacted]");
                i += 7 + n;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// A random id: `prefix` + 24 lower-case hex digits (96 bits). Ids are not secrets.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", hex_encode(&random_bytes::<12>()))
}

/// Constant-time equality of two byte strings (length may leak).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Human-comparable fingerprint of a public key: the first 16 hex digits of SHA-256 over the 32 key bytes,
/// in groups of four (`1a2b-3c4d-5e6f-7a8b`). `None` when `public_key` is not a valid base64url Ed25519 key.
pub fn fingerprint(public_key: &str) -> Option<String> {
    let bytes = parse_public_key(public_key)?;
    let hex = sha256_hex(&bytes);
    Some(format!("{}-{}-{}-{}", &hex[0..4], &hex[4..8], &hex[8..12], &hex[12..16]))
}

/// A new pairing code: 10 characters of [`PAIRING_ALPHABET`] shown as `ABCDE-FGHJK`.
pub fn new_pairing_code() -> String {
    let alphabet = PAIRING_ALPHABET.as_bytes();
    let raw = random_bytes::<10>();
    let chars: Vec<char> = raw.iter().map(|b| alphabet[(*b & 31) as usize] as char).collect();
    format!("{}-{}", chars[..5].iter().collect::<String>(), chars[5..].iter().collect::<String>())
}

/// Upper-case and without separators or spaces.
pub fn normalize_pairing_code(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace() && *c != '-').flat_map(char::to_uppercase).collect()
}

/// What a relay stores of a pairing code: SHA-256 hex over `ainum-pairing-v1\n<owner_id>\n<normalized code>`.
pub fn pairing_code_hash(owner_id: &str, code: &str) -> String {
    sha256_hex(format!("ainum-pairing-v1\n{owner_id}\n{}", normalize_pairing_code(code)).as_bytes())
}

/// Bytes of a valid base64url Ed25519 public key (32 bytes, a point on the curve).
pub fn parse_public_key(public_key: &str) -> Option<[u8; 32]> {
    let bytes: [u8; 32] = b64url_decode(public_key)?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()?;
    Some(bytes)
}

/// An Ed25519 key pair. The seed is the secret; keep it in the secret store of the device.
pub struct KeyPair {
    signing: SigningKey,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KeyPair({})", self.public_key())
    }
}

impl KeyPair {
    pub fn generate() -> Self {
        Self::from_seed(&random_bytes::<32>())
    }

    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self { signing: SigningKey::from_bytes(seed) }
    }

    /// Restores a key pair from [`KeyPair::seed`] output.
    pub fn from_seed_b64(seed: &str) -> Option<Self> {
        let bytes: [u8; 32] = b64url_decode(seed)?.try_into().ok()?;
        Some(Self::from_seed(&bytes))
    }

    /// The secret seed, base64url. Never send it anywhere.
    pub fn seed(&self) -> String {
        b64url_encode(&self.signing.to_bytes())
    }

    /// The public key, base64url, 43 characters.
    pub fn public_key(&self) -> String {
        b64url_encode(self.signing.verifying_key().as_bytes())
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.public_key()).expect("own key is valid")
    }

    pub fn sign(&self, message: &[u8]) -> String {
        b64url_encode(&self.signing.sign(message).to_bytes())
    }
}

/// Verifies a base64url Ed25519 signature (strict: rejects malleable encodings).
pub fn verify_signature(public_key: &str, message: &[u8], signature: &str) -> Result<(), SigError> {
    let key = parse_public_key(public_key).ok_or(SigError::BadKey)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| SigError::BadKey)?;
    let sig: [u8; 64] = b64url_decode(signature).and_then(|b| b.try_into().ok()).ok_or(SigError::BadSignatureEncoding)?;
    key.verify_strict(message, &Signature::from_bytes(&sig)).map_err(|_| SigError::Mismatch)
}

/// The three values of a signed request, as carried in headers (or in a job frame).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigParts {
    pub timestamp: u64,
    pub nonce: String,
    pub signature: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigError {
    BadKey,
    BadSignatureEncoding,
    BadBaseString,
    TimestampSkew,
    NonceInvalid,
    NonceReused,
    Mismatch,
}

impl SigError {
    pub fn code(self) -> &'static str {
        match self {
            SigError::BadKey => "signature_bad_key",
            SigError::BadSignatureEncoding => "signature_malformed",
            SigError::BadBaseString => "signature_malformed",
            SigError::TimestampSkew => "signature_timestamp",
            SigError::NonceInvalid => "signature_nonce_invalid",
            SigError::NonceReused => "signature_replayed",
            SigError::Mismatch => "signature_invalid",
        }
    }
}

/// Nonces are 16..=64 characters of `[A-Za-z0-9_-]`.
pub fn nonce_valid(nonce: &str) -> bool {
    (16..=64).contains(&nonce.len()) && nonce.bytes().all(is_b64url_byte)
}

pub fn new_nonce() -> String {
    b64url_encode(&random_bytes::<16>())
}

/// The text that is signed (no trailing newline):
///
/// ```text
/// AINUM-SIG-V1
/// <subject>
/// <METHOD upper-case>
/// <target: path and query exactly as sent>
/// <timestamp: unix seconds, decimal>
/// <nonce>
/// <lower-case hex SHA-256 of the body bytes>
/// ```
pub fn signature_base(subject: &str, method: &str, target: &str, timestamp: u64, nonce: &str, body: &[u8]) -> Result<String, SigError> {
    if [subject, method, target, nonce].iter().any(|p| p.contains('\n') || p.contains('\r')) {
        return Err(SigError::BadBaseString);
    }
    Ok(format!(
        "{SIGNATURE_VERSION_LINE}\n{subject}\n{}\n{target}\n{timestamp}\n{nonce}\n{}",
        method.to_ascii_uppercase(),
        sha256_hex(body)
    ))
}

pub fn sign_request(
    key: &KeyPair,
    subject: &str,
    method: &str,
    target: &str,
    timestamp: u64,
    nonce: &str,
    body: &[u8],
) -> Result<SigParts, SigError> {
    let base = signature_base(subject, method, target, timestamp, nonce, body)?;
    Ok(SigParts { timestamp, nonce: nonce.to_string(), signature: key.sign(base.as_bytes()) })
}

/// Checks the signature only (no clock, no replay state).
pub fn verify_request(public_key: &str, subject: &str, method: &str, target: &str, parts: &SigParts, body: &[u8]) -> Result<(), SigError> {
    let base = signature_base(subject, method, target, parts.timestamp, &parts.nonce, body)?;
    verify_signature(public_key, base.as_bytes(), &parts.signature)
}

/// The parts of a request a signature covers, besides the signature itself.
#[derive(Debug, Clone, Copy)]
pub struct RequestRef<'a> {
    pub subject: &'a str,
    pub method: &'a str,
    pub target: &'a str,
    pub body: &'a [u8],
}

/// Remembers recent nonces so that a captured request cannot be sent twice, and refuses timestamps outside
/// a window around the server's clock.
#[derive(Debug, Default)]
pub struct ReplayGuard {
    skew_secs: u64,
    seen: HashMap<String, u64>,
}

impl ReplayGuard {
    pub fn new(skew_secs: u64) -> Self {
        Self { skew_secs, seen: HashMap::new() }
    }

    pub fn skew_secs(&self) -> u64 {
        self.skew_secs
    }

    /// Full verification: nonce shape, timestamp window, signature, and only then the nonce is recorded
    /// (so an attacker cannot fill the cache with invalid requests).
    pub fn verify(&mut self, now: u64, public_key: &str, req: &RequestRef<'_>, parts: &SigParts) -> Result<(), SigError> {
        if !nonce_valid(&parts.nonce) {
            return Err(SigError::NonceInvalid);
        }
        if parts.timestamp.abs_diff(now) > self.skew_secs {
            return Err(SigError::TimestampSkew);
        }
        verify_request(public_key, req.subject, req.method, req.target, parts, req.body)?;
        self.prune(now);
        let key = format!("{}\n{}", req.subject, parts.nonce);
        if self.seen.contains_key(&key) {
            return Err(SigError::NonceReused);
        }
        self.seen.insert(key, parts.timestamp.max(now));
        Ok(())
    }

    fn prune(&mut self, now: u64) {
        let keep_for = self.skew_secs.saturating_mul(2);
        self.seen.retain(|_, t| t.saturating_add(keep_for) >= now);
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape_and_hash() {
        let t = new_token();
        assert!(looks_like_token(&t), "{t}");
        assert_eq!(t.len(), 47);
        assert_eq!(token_hash(&t).len(), 64);
        assert_ne!(new_token(), t);
        assert!(!looks_like_token("agt_short"));
        assert!(!looks_like_token(&t.replace("agt_", "xxx_")));
    }

    #[test]
    fn redaction_removes_tokens_and_bearer() {
        let t = new_token();
        let line = format!("GET /v1/models Authorization: Bearer {t} token={t} end");
        let r = redact_tokens(&line);
        assert!(!r.contains(&t[4..]), "{r}");
        assert!(r.contains("Bearer [redacted]"));
        assert!(r.ends_with(" end"));
        assert_eq!(redact_tokens("日本語 agt_ ok"), "日本語 agt_ ok");
    }

    #[test]
    fn pairing_code_roundtrip() {
        let c = new_pairing_code();
        assert_eq!(c.len(), 11);
        assert_eq!(normalize_pairing_code(&c.to_lowercase()), normalize_pairing_code(&c));
        assert_eq!(pairing_code_hash("own_a", &c), pairing_code_hash("own_a", &c.replace('-', " ")));
        assert_ne!(pairing_code_hash("own_a", &c), pairing_code_hash("own_b", &c));
    }

    #[test]
    fn sign_verify_and_tamper() {
        let kp = KeyPair::generate();
        let p = sign_request(&kp, "grant:g1", "post", "/v1/chat/completions", 1000, &new_nonce(), b"{}").unwrap();
        assert_eq!(verify_request(&kp.public_key(), "grant:g1", "POST", "/v1/chat/completions", &p, b"{}"), Ok(()));
        assert_eq!(verify_request(&kp.public_key(), "grant:g1", "POST", "/v1/chat/completions", &p, b"{ }"), Err(SigError::Mismatch));
        assert_eq!(verify_request(&kp.public_key(), "grant:g2", "POST", "/v1/chat/completions", &p, b"{}"), Err(SigError::Mismatch));
        assert_eq!(verify_request(&kp.public_key(), "grant:g1", "POST", "/v1/models", &p, b"{}"), Err(SigError::Mismatch));
        let other = KeyPair::generate();
        assert_eq!(verify_request(&other.public_key(), "grant:g1", "POST", "/v1/chat/completions", &p, b"{}"), Err(SigError::Mismatch));
    }

    #[test]
    fn newline_in_fields_is_refused() {
        assert_eq!(signature_base("a\nb", "GET", "/", 1, "n", b""), Err(SigError::BadBaseString));
        assert_eq!(signature_base("a", "GET", "/\nx", 1, "n", b""), Err(SigError::BadBaseString));
    }

    #[test]
    fn replay_guard_window_and_nonce() {
        let kp = KeyPair::generate();
        let mut g = ReplayGuard::new(300);
        let nonce = new_nonce();
        let p = sign_request(&kp, "owner:o", "GET", "/x", 10_000, &nonce, b"").unwrap();
        assert_eq!(
            g.verify(10_000, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &p),
            Ok(())
        );
        assert_eq!(
            g.verify(10_001, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &p),
            Err(SigError::NonceReused)
        );
        // outside the window, both directions
        let old = sign_request(&kp, "owner:o", "GET", "/x", 10_000, &new_nonce(), b"").unwrap();
        assert_eq!(
            g.verify(10_301, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &old),
            Err(SigError::TimestampSkew)
        );
        let future = sign_request(&kp, "owner:o", "GET", "/x", 10_400, &new_nonce(), b"").unwrap();
        assert_eq!(
            g.verify(10_000, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &future),
            Err(SigError::TimestampSkew)
        );
        // a forged request does not poison the cache
        let forged = SigParts {
            signature: kp.sign(b"other"),
            ..sign_request(&kp, "owner:o", "GET", "/x", 10_000, "AAAAAAAAAAAAAAAAAAAAAA", b"").unwrap()
        };
        assert_eq!(
            g.verify(10_000, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &forged),
            Err(SigError::Mismatch)
        );
        assert_eq!(g.len(), 1);
        // bad nonce shape
        let short = sign_request(&kp, "owner:o", "GET", "/x", 10_000, "abc", b"").unwrap();
        assert_eq!(
            g.verify(10_000, &kp.public_key(), &RequestRef { subject: "owner:o", method: "GET", target: "/x", body: b"" }, &short),
            Err(SigError::NonceInvalid)
        );
    }

    #[test]
    fn replay_guard_prunes_old_nonces() {
        let kp = KeyPair::generate();
        let mut g = ReplayGuard::new(10);
        for i in 0..5u64 {
            let p = sign_request(&kp, "s", "GET", "/", 100 + i, &new_nonce(), b"").unwrap();
            g.verify(100 + i, &kp.public_key(), &RequestRef { subject: "s", method: "GET", target: "/", body: b"" }, &p).unwrap();
        }
        assert_eq!(g.len(), 5);
        let p = sign_request(&kp, "s", "GET", "/", 200, &new_nonce(), b"").unwrap();
        g.verify(200, &kp.public_key(), &RequestRef { subject: "s", method: "GET", target: "/", body: b"" }, &p).unwrap();
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn fingerprint_format() {
        let kp = KeyPair::from_seed(&[7u8; 32]);
        let fp = kp.fingerprint();
        assert_eq!(fp.len(), 19);
        assert_eq!(fp.matches('-').count(), 3);
        assert!(fingerprint("not a key").is_none());
        assert!(fingerprint(&b64url_encode(&[0u8; 31])).is_none());
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
