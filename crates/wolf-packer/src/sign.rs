//! Signing keys and the DER structures an APK signature needs: a self-signed certificate, the
//! PKCS#7 `CERT.EC` of the v1 (JAR) signature, and ECDSA P-256 signatures with SHA-256 (DER
//! `(r, s)`, deterministic per RFC 6979). All pure Rust (`RustCrypto` `p256` and `sha2`); no
//! OpenSSL, no `keytool`.

use std::path::Path;

use p256::SecretKey;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey as EcdsaSigningKey};
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use sha2::{Digest, Sha256};

use crate::error::{PackError, Result};

/// The name of the persistent key a creator's exports are signed with.
pub const CREATOR_KEY_FILE: &str = "creator-signing.pem";

fn signing_error(error: impl std::fmt::Display) -> PackError {
    PackError::Signing(error.to_string())
}

// --- base64 ---------------------------------------------------------------------------------

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
#[must_use]
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for position in 0..4 {
            if position <= chunk.len() {
                out.push(char::from(
                    ALPHABET[((word >> (18 - 6 * position)) & 63) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decodes base64, ignoring ASCII whitespace.
///
/// # Errors
/// [`PackError::Signing`] for a character outside the alphabet.
pub fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return Err(PackError::Signing("invalid base64 character".into())),
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap_or(0));
        }
    }
    Ok(out)
}

// --- DER ------------------------------------------------------------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(u8::try_from(len).unwrap_or(0));
    } else {
        let bytes: Vec<u8> = len
            .to_be_bytes()
            .iter()
            .copied()
            .skip_while(|b| *b == 0)
            .collect();
        out.push(0x80 | u8::try_from(bytes.len()).unwrap_or(0));
        out.extend_from_slice(&bytes);
    }
    out.extend_from_slice(content);
    out
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|part| part.iter().copied()).collect()
}

fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, &concat(parts))
}

fn set(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x31, &concat(parts))
}

fn integer(unsigned_big_endian: &[u8]) -> Vec<u8> {
    let trimmed: Vec<u8> = unsigned_big_endian
        .iter()
        .copied()
        .skip_while(|b| *b == 0)
        .collect();
    let mut content = Vec::with_capacity(trimmed.len() + 1);
    if trimmed.first().is_none_or(|first| first & 0x80 != 0) {
        content.push(0);
    }
    content.extend_from_slice(&trimmed);
    tlv(0x02, &content)
}

fn oid(arcs: &[u64]) -> Vec<u8> {
    let mut content = vec![u8::try_from(arcs[0] * 40 + arcs[1]).unwrap_or(0)];
    for &arc in &arcs[2..] {
        let mut group = vec![u8::try_from(arc & 0x7f).unwrap_or(0)];
        let mut rest = arc >> 7;
        while rest > 0 {
            group.push(0x80 | u8::try_from(rest & 0x7f).unwrap_or(0));
            rest >>= 7;
        }
        group.reverse();
        content.extend_from_slice(&group);
    }
    tlv(0x06, &content)
}

const NULL: [u8; 2] = [0x05, 0x00];

/// An `AlgorithmIdentifier` with `NULL` parameters (the digest algorithms).
fn algorithm(arcs: &[u64]) -> Vec<u8> {
    sequence(&[&oid(arcs), &NULL])
}

/// An `AlgorithmIdentifier` without parameters, as RFC 5758 requires for `ecdsa-with-SHA256`.
fn algorithm_absent_parameters(arcs: &[u64]) -> Vec<u8> {
    sequence(&[&oid(arcs)])
}

/// `ecdsa-with-SHA256`, the signature algorithm of the certificate and of the `SignerInfo`.
const ECDSA_WITH_SHA256: [u64; 7] = [1, 2, 840, 10_045, 4, 3, 2];
const SHA256: [u64; 9] = [2, 16, 840, 1, 101, 3, 4, 2, 1];

/// One DER element read from `data`: `(tag, content, whole element, rest)`.
type Element<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

fn read_element(data: &[u8]) -> Result<Element<'_>> {
    let bad = || PackError::Signing("malformed DER".into());
    let tag = *data.first().ok_or_else(bad)?;
    let first = *data.get(1).ok_or_else(bad)?;
    let (len, header) = if first < 0x80 {
        (usize::from(first), 2)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 {
            return Err(bad());
        }
        let bytes = data.get(2..2 + count).ok_or_else(bad)?;
        (
            bytes
                .iter()
                .fold(0usize, |acc, b| (acc << 8) | usize::from(*b)),
            2 + count,
        )
    };
    let end = header
        .checked_add(len)
        .filter(|end| *end <= data.len())
        .ok_or_else(bad)?;
    Ok((tag, &data[header..end], &data[..end], &data[end..]))
}

/// The parts of a certificate the PKCS#7 `SignerInfo` and the key check need.
struct CertificateParts {
    issuer: Vec<u8>,
    serial: Vec<u8>,
    public_key_info: Vec<u8>,
}

fn parse_certificate(der: &[u8]) -> Result<CertificateParts> {
    let (tag, certificate, _, _) = read_element(der)?;
    if tag != 0x30 {
        return Err(PackError::Signing(
            "certificate is not a DER sequence".into(),
        ));
    }
    let (_, tbs, _, _) = read_element(certificate)?;
    let (mut tag, mut content, mut whole, mut rest) = read_element(tbs)?;
    if tag == 0xa0 {
        (tag, content, whole, rest) = read_element(rest)?;
    }
    let _ = (tag, content);
    let serial = whole.to_vec();
    let (_, _, _, rest) = read_element(rest)?; // signature algorithm
    let (_, _, issuer, rest) = read_element(rest)?;
    let (_, _, _, rest) = read_element(rest)?; // validity
    let (_, _, _, rest) = read_element(rest)?; // subject
    let (_, _, public_key_info, _) = read_element(rest)?;
    Ok(CertificateParts {
        issuer: issuer.to_vec(),
        serial,
        public_key_info: public_key_info.to_vec(),
    })
}

fn pem_blocks(text: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(label) = line
            .trim()
            .strip_prefix("-----BEGIN ")
            .and_then(|l| l.strip_suffix("-----"))
        else {
            continue;
        };
        let mut body = String::new();
        for line in lines.by_ref() {
            if line.trim().starts_with("-----END ") {
                break;
            }
            body.push_str(line.trim());
        }
        blocks.push((label.to_string(), body));
    }
    blocks
}

fn pem_encode(label: &str, der: &[u8]) -> String {
    let encoded = base64_encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// An ECDSA P-256 signing key with its certificate.
#[derive(Clone)]
pub struct SigningKey {
    key: EcdsaSigningKey,
    certificate: Vec<u8>,
    parts: std::sync::Arc<(Vec<u8>, Vec<u8>, Vec<u8>)>,
}

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKey")
            .field("certificate_bytes", &self.certificate.len())
            .finish_non_exhaustive()
    }
}

impl SigningKey {
    fn with_certificate(key: EcdsaSigningKey, certificate: Vec<u8>) -> Result<Self> {
        let parts = parse_certificate(&certificate)?;
        let ours = key
            .verifying_key()
            .to_public_key_der()
            .map_err(signing_error)?;
        if ours.as_bytes() != parts.public_key_info.as_slice() {
            return Err(PackError::Signing(
                "the certificate does not belong to the private key".into(),
            ));
        }
        Ok(Self {
            key,
            certificate,
            parts: std::sync::Arc::new((parts.issuer, parts.serial, parts.public_key_info)),
        })
    }

    /// A new ECDSA P-256 key with a self-signed certificate (`CN=EASYWolf Creator`).
    ///
    /// # Errors
    /// [`PackError::Signing`] when the system random number generator fails or the certificate
    /// cannot be signed.
    pub fn generate() -> Result<Self> {
        let key = EcdsaSigningKey::try_generate().map_err(signing_error)?;
        Self::from_key(key)
    }

    /// `key` with a self-signed certificate made from it: the same key always gives the same
    /// certificate (fixed validity, serial from the public key, deterministic signature).
    ///
    /// # Errors
    /// [`PackError::Signing`] when the certificate cannot be signed.
    pub fn from_key(key: EcdsaSigningKey) -> Result<Self> {
        let spki = key
            .verifying_key()
            .to_public_key_der()
            .map_err(signing_error)?;
        let spki = spki.as_bytes();
        let mut serial = Sha256::digest(spki)[..8].to_vec();
        serial[0] &= 0x7f;
        if serial.iter().all(|b| *b == 0) {
            serial[7] = 1;
        }
        let common_name = oid(&[2, 5, 4, 3]);
        let name = sequence(&[&set(&[&sequence(&[
            &common_name,
            &tlv(0x0c, b"EASYWolf Creator"),
        ])])]);
        let validity = sequence(&[&tlv(0x17, b"200101000000Z"), &tlv(0x18, b"20700101000000Z")]);
        let signature_algorithm = algorithm_absent_parameters(&ECDSA_WITH_SHA256);
        let tbs = sequence(&[
            &tlv(0xa0, &integer(&[2])),
            &integer(&serial),
            &signature_algorithm,
            &name,
            &validity,
            &name,
            spki,
        ]);
        let signature = Self::raw_sign(&key, &tbs);
        let mut bits = vec![0u8];
        bits.extend_from_slice(&signature);
        let certificate = sequence(&[&tbs, &signature_algorithm, &tlv(0x03, &bits)]);
        Self::with_certificate(key, certificate)
    }

    /// Reads a P-256 private key (PKCS#8 `PRIVATE KEY` or SEC1 `EC PRIVATE KEY` PEM) and, when
    /// the text has one, its `CERTIFICATE`; without a certificate a self-signed one is made.
    ///
    /// # Errors
    /// [`PackError::Signing`] for text with no readable P-256 key, or a certificate that does
    /// not match it.
    pub fn from_pem(pem: &str) -> Result<Self> {
        let blocks = pem_blocks(pem);
        let key = blocks
            .iter()
            .find_map(|(label, body)| {
                let der = base64_decode(body).ok()?;
                match label.as_str() {
                    "PRIVATE KEY" => EcdsaSigningKey::from_pkcs8_der(&der).ok(),
                    "EC PRIVATE KEY" => SecretKey::from_sec1_der(&der)
                        .ok()
                        .map(EcdsaSigningKey::from),
                    _ => None,
                }
            })
            .ok_or_else(|| {
                PackError::Signing("no P-256 private key (PKCS#8 or SEC1 PEM) found".into())
            })?;
        match blocks.into_iter().find(|(label, _)| label == "CERTIFICATE") {
            Some((_, body)) => Self::with_certificate(key, base64_decode(&body)?),
            None => Self::from_key(key),
        }
    }

    /// Reads a key file (and a separate certificate file when given).
    ///
    /// # Errors
    /// I/O errors, and [`PackError::Unsupported`] for a binary `.p12`/`.pfx` keystore.
    pub fn from_files(key_path: &Path, certificate_path: Option<&Path>) -> Result<Self> {
        let text = std::fs::read(key_path).map_err(|source| PackError::io(key_path, source))?;
        let mut text = String::from_utf8(text).map_err(|_| {
            PackError::Unsupported(
                "binary keystores (.p12/.pfx/.jks) are not read: export the key as PEM".into(),
            )
        })?;
        if let Some(path) = certificate_path {
            text.push('\n');
            text.push_str(
                &std::fs::read_to_string(path).map_err(|source| PackError::io(path, source))?,
            );
        }
        Self::from_pem(&text)
    }

    /// The persistent creator key at `path`: read when the file exists, generated and written
    /// (private key, then its certificate) when not, so repeat exports upgrade cleanly.
    ///
    /// # Errors
    /// I/O and key errors.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            return Self::from_files(path, None);
        }
        let key = Self::generate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PackError::io(parent, source))?;
        }
        std::fs::write(path, key.to_pem()?).map_err(|source| PackError::io(path, source))?;
        Ok(key)
    }

    /// The key (PKCS#8) and its certificate as PEM.
    ///
    /// # Errors
    /// [`PackError::Signing`] when the key cannot be encoded.
    pub fn to_pem(&self) -> Result<String> {
        let key = self
            .key
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(signing_error)?;
        Ok(format!(
            "{}{}",
            key.as_str(),
            pem_encode("CERTIFICATE", &self.certificate)
        ))
    }

    /// The X.509 certificate, DER.
    #[must_use]
    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate
    }

    /// The public key as a DER `SubjectPublicKeyInfo`.
    #[must_use]
    pub fn public_key_der(&self) -> &[u8] {
        &self.parts.2
    }

    fn raw_sign(key: &EcdsaSigningKey, message: &[u8]) -> Vec<u8> {
        let signature: Signature = key.sign(message);
        signature.to_der().as_bytes().to_vec()
    }

    /// ECDSA P-256 with SHA-256 over `message`: a DER `(r, s)` `Ecdsa-Sig-Value`, deterministic
    /// (RFC 6979), so the same key and message always give the same signature.
    #[must_use]
    pub fn sign_sha256(&self, message: &[u8]) -> Vec<u8> {
        Self::raw_sign(&self.key, message)
    }

    /// The PKCS#7 `SignedData` (detached, SHA-256 with ECDSA) over `content`: the `META-INF/CERT.EC`
    /// of a v1 signature whose signature file is `content`.
    #[must_use]
    pub fn pkcs7_signature(&self, content: &[u8]) -> Vec<u8> {
        let (issuer, serial, _) = (&self.parts.0, &self.parts.1, &self.parts.2);
        let digest_algorithm = algorithm(&SHA256);
        let signer_info = sequence(&[
            &integer(&[1]),
            &sequence(&[issuer, serial]),
            &digest_algorithm,
            &algorithm_absent_parameters(&ECDSA_WITH_SHA256),
            &tlv(0x04, &self.sign_sha256(content)),
        ]);
        let signed_data = sequence(&[
            &integer(&[1]),
            &set(&[&digest_algorithm]),
            &sequence(&[&oid(&[1, 2, 840, 113_549, 1, 7, 1])]),
            &tlv(0xa0, &self.certificate),
            &set(&[&signer_info]),
        ]);
        sequence(&[
            &oid(&[1, 2, 840, 113_549, 1, 7, 2]),
            &tlv(0xa0, &signed_data),
        ])
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;

    pub(crate) fn test_key() -> SigningKey {
        static KEY: std::sync::OnceLock<SigningKey> = std::sync::OnceLock::new();
        KEY.get_or_init(|| SigningKey::generate().unwrap()).clone()
    }

    pub(crate) fn verify(key: &SigningKey, message: &[u8], signature: &[u8]) -> bool {
        let Ok(signature) = Signature::from_der(signature) else {
            return false;
        };
        key.key.verifying_key().verify(message, &signature).is_ok()
    }

    /// Whether `haystack` contains `needle` as a run of bytes.
    pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn base64_round_trips_and_matches_known_values() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_decode("Zm9v\nYmFy").unwrap(), b"foobar");
        assert_eq!(base64_decode("Zm8=").unwrap(), b"fo");
        assert!(base64_decode("a*b").is_err());
        let data: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&data)).unwrap(), data);
    }

    #[test]
    fn der_primitives_encode_as_specified() {
        assert_eq!(integer(&[0x80]), [0x02, 0x02, 0x00, 0x80]);
        assert_eq!(integer(&[0, 0, 5]), [0x02, 0x01, 0x05]);
        // ecdsa-with-SHA256, 1.2.840.10045.4.3.2.
        assert_eq!(
            oid(&ECDSA_WITH_SHA256),
            [0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]
        );
        assert_eq!(tlv(0x04, &[0; 200])[..3], [0x04, 0x81, 200]);
        // id-sha256 carries NULL parameters, ecdsa-with-SHA256 has none (RFC 5758).
        assert_eq!(
            algorithm(&SHA256),
            [
                0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
                0x00
            ]
        );
        assert_eq!(
            algorithm_absent_parameters(&ECDSA_WITH_SHA256),
            [
                0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02
            ]
        );
    }

    #[test]
    fn the_self_signed_certificate_is_deterministic_and_verifies() {
        let key = test_key();
        let again = SigningKey::from_key(key.key.clone()).unwrap();
        assert_eq!(key.certificate_der(), again.certificate_der());
        let parts = parse_certificate(key.certificate_der()).unwrap();
        assert_eq!(parts.public_key_info, key.public_key_der());
        // The certificate's own signature verifies over its TBS part.
        let (_, certificate, _, _) = read_element(key.certificate_der()).unwrap();
        let (_, _, tbs, rest) = read_element(certificate).unwrap();
        let (_, _, algorithm_identifier, rest) = read_element(rest).unwrap();
        assert_eq!(
            algorithm_identifier,
            algorithm_absent_parameters(&ECDSA_WITH_SHA256)
        );
        let (_, bits, _, _) = read_element(rest).unwrap();
        assert!(verify(&key, tbs, &bits[1..]));
    }

    #[test]
    fn the_public_key_is_a_p256_subject_public_key_info() {
        let key = test_key();
        let (tag, spki, _, rest) = read_element(key.public_key_der()).unwrap();
        assert_eq!((tag, rest.len()), (0x30, 0));
        // AlgorithmIdentifier { id-ecPublicKey 1.2.840.10045.2.1, prime256v1 1.2.840.10045.3.1.7 }.
        let (_, _, algorithm_identifier, rest) = read_element(spki).unwrap();
        assert_eq!(
            algorithm_identifier,
            sequence(&[
                &oid(&[1, 2, 840, 10_045, 2, 1]),
                &oid(&[1, 2, 840, 10_045, 3, 1, 7]),
            ])
        );
        // BIT STRING: no unused bits, then an uncompressed 65-byte point.
        let (tag, bits, _, _) = read_element(rest).unwrap();
        assert_eq!(tag, 0x03);
        assert_eq!((bits[0], bits[1], bits.len()), (0, 0x04, 66));
        assert!(contains(key.certificate_der(), &oid(&ECDSA_WITH_SHA256)));
    }

    #[test]
    fn keys_round_trip_through_pem_and_files() {
        let key = test_key();
        let pem = key.to_pem().unwrap();
        assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert!(pem.contains("-----BEGIN CERTIFICATE-----"));
        let again = SigningKey::from_pem(&pem).unwrap();
        assert_eq!(again.certificate_der(), key.certificate_der());
        assert_eq!(again.sign_sha256(b"x"), key.sign_sha256(b"x"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(CREATOR_KEY_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &pem).unwrap();
        assert_eq!(
            SigningKey::load_or_create(&path).unwrap().certificate_der(),
            key.certificate_der()
        );
        assert!(SigningKey::from_pem("garbage").is_err());
        let binary = dir.path().join("x.p12");
        std::fs::write(&binary, [0x30, 0x82, 0xff, 0xfe, 0x80]).unwrap();
        assert!(matches!(
            SigningKey::from_files(&binary, None),
            Err(PackError::Unsupported(_))
        ));
    }

    #[test]
    fn the_default_key_is_p256_and_load_or_create_persists_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config").join(CREATOR_KEY_FILE);
        let created = SigningKey::load_or_create(&path).unwrap();
        assert!(path.is_file());
        let again = SigningKey::load_or_create(&path).unwrap();
        assert_eq!(created.certificate_der(), again.certificate_der());
        assert_eq!(created.sign_sha256(b"m"), again.sign_sha256(b"m"));
        // RFC 6979: the same key and message always give the same DER (r, s) signature.
        let signature = created.sign_sha256(b"m");
        assert_eq!(signature[0], 0x30);
        assert!(verify(&created, b"m", &signature));
        let pem = std::fs::read_to_string(&path).unwrap();
        assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----"));
    }

    #[test]
    fn a_certificate_of_another_key_is_refused() {
        let key = test_key();
        let other = SigningKey::generate().unwrap();
        let mixed = format!(
            "{}{}",
            key.key.to_pkcs8_pem(LineEnding::LF).unwrap().as_str(),
            pem_encode("CERTIFICATE", other.certificate_der())
        );
        assert!(SigningKey::from_pem(&mixed).is_err());
    }

    #[test]
    fn a_sec1_ec_private_key_pem_is_read() {
        let key = test_key();
        let secret = SecretKey::from(key.key.clone());
        let sec1 = secret.to_sec1_der().unwrap();
        let pem = pem_encode("EC PRIVATE KEY", &sec1);
        let again = SigningKey::from_pem(&pem).unwrap();
        assert_eq!(again.certificate_der(), key.certificate_der());
    }

    #[test]
    fn pkcs7_carries_the_certificate_and_a_valid_signature() {
        let key = test_key();
        let content = b"Signature-Version: 1.0\r\n\r\n";
        let pkcs7 = key.pkcs7_signature(content);
        // ContentInfo -> [0] -> SignedData; the signature is the last OCTET STRING of SignerInfo.
        let (_, content_info, _, _) = read_element(&pkcs7).unwrap();
        let (_, _, _, rest) = read_element(content_info).unwrap(); // OID
        let (_, explicit, _, _) = read_element(rest).unwrap();
        let (_, signed_data, _, _) = read_element(explicit).unwrap();
        let (_, _, _, rest) = read_element(signed_data).unwrap(); // version
        let (_, _, _, rest) = read_element(rest).unwrap(); // digestAlgorithms
        let (_, _, _, rest) = read_element(rest).unwrap(); // contentInfo
        let (tag, certificates, _, rest) = read_element(rest).unwrap();
        assert_eq!(tag, 0xa0);
        assert_eq!(certificates, key.certificate_der());
        let (_, signer_infos, _, _) = read_element(rest).unwrap();
        let (_, signer_info, _, _) = read_element(signer_infos).unwrap();
        assert!(contains(signer_info, &oid(&ECDSA_WITH_SHA256)));
        let mut rest = signer_info;
        let mut last = &[][..];
        while !rest.is_empty() {
            let (tag, body, _, next) = read_element(rest).unwrap();
            if tag == 0x04 {
                last = body;
            }
            rest = next;
        }
        assert!(verify(&key, content, last));
        assert!(!verify(&key, b"other", last));
    }
}
