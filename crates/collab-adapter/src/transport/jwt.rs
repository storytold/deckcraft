//! The JWT exchange: the host-side [`Authenticator`] for a cabinet-issued token.
//!
//! The token is a compact JWS (RFC 7515) signed with HS256. Its claims are the cabinet's identity
//! — `sub` (the account), `sid` (the cabinet session), `app`, `doc`, `role` and `exp`. The room
//! compares the application and the document against its own and refuses an expired token with a
//! non-retryable `expired` answer; a fresh token is a new connection, not a resend. The signing
//! key stays on the host: [`JwtAuthenticator::issue`] is the cabinet's half and
//! [`Authenticator::identify`] the room's.
//!
//! SHA-256, HMAC and base64url are implemented here with the published vectors as tests, so the
//! dependency list does not grow. The secret never enters a message or an error, and a token over
//! [`MAX_TOKEN_LEN`] bytes is refused before it is decoded.

use serde::{Deserialize, Serialize};

use crate::contract::Role;

use super::wire::{AuthError, Authenticator, Claims, Token};

/// A token longer than this is refused before decoding: the wire is input, not a promise.
pub const MAX_TOKEN_LEN: usize = 8 * 1024;

/// The claims a cabinet signs. `iat` and `exp` are seconds since the Unix epoch (RFC 7519).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwtClaims {
    pub sub: String,
    pub app: String,
    pub doc: String,
    pub role: Role,
    pub sid: String,
    #[serde(default)]
    pub iat: u64,
    pub exp: u64,
}

/// The only header this exchange accepts; an unsigned or another-algorithm token is refused.
#[derive(Clone, Debug, Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    typ: Option<String>,
}

/// The host's verifier and the cabinet's signer over one HS256 key.
#[derive(Clone)]
pub struct JwtAuthenticator {
    secret: Vec<u8>,
    app: String,
    doc: String,
}

impl JwtAuthenticator {
    pub fn new(secret: impl Into<Vec<u8>>, app: impl Into<String>, doc: impl Into<String>) -> Self {
        JwtAuthenticator { secret: secret.into(), app: app.into(), doc: doc.into() }
    }

    /// The cabinet half: sign the claims into the compact token the client sends. Signing is not
    /// part of [`Authenticator`] because only the issuer needs it.
    pub fn issue(&self, claims: &JwtClaims) -> Result<Token, serde_json::Error> {
        let header = base64url_encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = base64url_encode(&serde_json::to_vec(claims)?);
        let signing_input = format!("{header}.{payload}");
        let signature = base64url_encode(&hmac_sha256(&self.secret, signing_input.as_bytes()));
        Ok(Token::new(format!("{signing_input}.{signature}")))
    }

    /// The room half: verify the signature first, then the identity, then the clock. The order
    /// keeps a forged payload from reaching the claims parser under a valid-looking header.
    pub fn verify(&self, token: &Token, now: u64) -> Result<JwtClaims, AuthError> {
        let text = token.expose();
        if text.len() > MAX_TOKEN_LEN {
            return Err(AuthError::invalid("the token is too long"));
        }
        let mut parts = text.split('.');
        let (Some(head), Some(body), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(AuthError::invalid("the token is not a compact JWS"));
        };
        let header: Header = serde_json::from_slice(&base64url_decode(head).ok_or_else(|| AuthError::invalid("the header is not base64url"))?)
            .map_err(|_| AuthError::invalid("the header is not JSON"))?;
        if header.alg != "HS256" {
            return Err(AuthError::unsupported("the token uses another signature algorithm"));
        }
        if header.typ.as_deref().is_some_and(|typ| typ != "JWT") {
            return Err(AuthError::invalid("the token type is not JWT"));
        }
        let expected = hmac_sha256(&self.secret, format!("{head}.{body}").as_bytes());
        let given = base64url_decode(signature).ok_or_else(|| AuthError::invalid("the signature is not base64url"))?;
        if given.len() != expected.len() || !constant_time_eq(&given, &expected) {
            return Err(AuthError::signature());
        }
        let payload = base64url_decode(body).ok_or_else(|| AuthError::invalid("the payload is not base64url"))?;
        let claims: JwtClaims = serde_json::from_slice(&payload).map_err(|_| AuthError::invalid("the payload is not a claims document"))?;
        if claims.sub.is_empty() {
            return Err(AuthError::invalid("the token has no subject"));
        }
        if claims.sid.is_empty() {
            return Err(AuthError::invalid("the token has no cabinet session"));
        }
        if claims.exp <= now {
            return Err(AuthError::expired());
        }
        if claims.app != self.app {
            return Err(AuthError::wrong_app());
        }
        if claims.doc != self.doc {
            return Err(AuthError::wrong_doc());
        }
        Ok(claims)
    }
}

impl Authenticator for JwtAuthenticator {
    fn identify(&self, token: &Token, now: u64) -> Result<Claims, AuthError> {
        let claims = self.verify(token, now)?;
        Ok(Claims { sub: claims.sub, app: claims.app, doc: claims.doc, role: claims.role, sid: claims.sid, exp: claims.exp })
    }
}

impl std::fmt::Debug for JwtAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtAuthenticator").field("app", &self.app).field("doc", &self.doc).finish_non_exhaustive()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut difference = (a.len() ^ b.len()) as u8;
    for (left, right) in a.iter().zip(b) {
        difference |= left ^ right;
    }
    difference == 0
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let combined = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(ALPHABET[((combined >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((combined >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((combined >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(combined & 0x3f) as usize] as char);
        }
    }
    out
}

fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    // A dangling sextet or non-zero leftover bits mean the encoding was not canonical.
    if bits >= 6 || buffer != 0 {
        return None;
    }
    Some(out)
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 (FIPS 180-4). Fixed-size output, so a caller can compare it without allocating.
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let bits = (data.len() as u64).wrapping_mul(8);
    let mut message = Vec::with_capacity(data.len() + 72);
    message.extend_from_slice(data);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_be_bytes());

    let mut words = [0u32; 64];
    for chunk in message.as_chunks::<64>().0 {
        for (slot, word) in words.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = words[i - 15].rotate_right(7) ^ words[i - 15].rotate_right(18) ^ (words[i - 15] >> 3);
            let s1 = words[i - 2].rotate_right(17) ^ words[i - 2].rotate_right(19) ^ (words[i - 2] >> 10);
            words[i] = words[i - 16].wrapping_add(s0).wrapping_add(words[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(choice).wrapping_add(K[i]).wrapping_add(words[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = [0u8; 32];
    for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        slot.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// HMAC-SHA256 (RFC 2104).
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha256(key));
    } else {
        for (slot, byte) in block.iter_mut().zip(key) {
            *slot = *byte;
        }
    }
    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend(block.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(message);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(96);
    outer.extend(block.iter().map(|byte| byte ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

#[cfg(test)]
mod tests {
    use super::{base64url_decode, base64url_encode, hmac_sha256, sha256};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_fips_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(hex(&hmac_sha256(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
    }

    #[test]
    fn base64url_round_trips_and_refuses_non_canonical_input() {
        assert_eq!(base64url_encode(b""), "");
        assert_eq!(base64url_encode(b"f"), "Zg");
        assert_eq!(base64url_encode(b"fo"), "Zm8");
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_decode("Zm9v").as_deref(), Some(b"foo".as_slice()));
        assert_eq!(base64url_decode("Zg").as_deref(), Some(b"f".as_slice()));
        assert_eq!(base64url_decode("aGVsbG8").as_deref(), Some(b"hello".as_slice()));
        assert!(base64url_decode("a").is_none());
        assert!(base64url_decode("Zg==").is_none());
        assert!(base64url_decode("Z*").is_none());
    }
}
