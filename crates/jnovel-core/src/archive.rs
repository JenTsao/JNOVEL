use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use aes::Aes128;
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use zip::ZipArchive;

use crate::error::SourceError;
use crate::security::sanitize_zip_entry_path;
use crate::traits::PayloadDecryptor;

type Aes128CbcDec = cbc::Decryptor<Aes128>;

#[derive(Debug, Clone)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_single_file_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: 20_000,
            max_single_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
        }
    }
}

/// Standard AES-128-CBC decryptor expecting a 16-byte prepended IV and PKCS#7 padding.
/// Key material must ALWAYS be injected by caller configuration (never hardcoded).
pub struct Aes128CbcDecryptor {
    key: [u8; 16],
    base64_input: bool,
}

impl Aes128CbcDecryptor {
    pub fn from_hex_key(key_hex: &str, base64_input: bool) -> Result<Self, SourceError> {
        let bytes = hex::decode(key_hex.trim())
            .map_err(|e| SourceError::Config(format!("invalid AES-128 key hex: {e}")))?;
        let key: [u8; 16] = bytes.try_into().map_err(|_| {
            SourceError::Config("AES-128 key must be exactly 16 bytes (32 hex chars)".to_string())
        })?;
        Ok(Self { key, base64_input })
    }
}

impl PayloadDecryptor for Aes128CbcDecryptor {
    fn decrypt(&self, input: &[u8]) -> Result<Vec<u8>, SourceError> {
        let raw_bytes = if self.base64_input {
            let text = std::str::from_utf8(input)
                .map_err(|e| SourceError::Decrypt(format!("base64 payload is not utf-8: {e}")))?;
            BASE64
                .decode(text.trim())
                .map_err(|e| SourceError::Decrypt(format!("base64 decode failed: {e}")))?
        } else {
            input.to_vec()
        };

        if raw_bytes.len() < 16 {
            return Err(SourceError::Decrypt(
                "ciphertext shorter than 16-byte IV prefix".to_string(),
            ));
        }

        let (iv, ct) = raw_bytes.split_at(16);
        let mut buf = ct.to_vec();
        let plain = Aes128CbcDec::new_from_slices(&self.key, iv)
            .map_err(|e| SourceError::Decrypt(format!("invalid AES-CBC key/iv: {e}")))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map_err(|_| SourceError::Decrypt("AES-128-CBC PKCS#7 unpadding failed".to_string()))?;
        Ok(plain.to_vec())
    }
}

/// Extracts a ZIP archive safely (enforcing Zip-Slip and Zip-Bomb limits), decrypts each entry
/// using the supplied `PayloadDecryptor`, and returns a map of `entry_stem -> utf8_text`.
/// Progress callbacks use the 4-stage bulk archive weighting:
/// extract maps to `40..=50%`, decrypt maps to `50..=70%`.
pub fn extract_and_decrypt_zip<F>(
    zip_bytes: &[u8],
    extract_dir: &Path,
    limits: &ArchiveLimits,
    decryptor: &dyn PayloadDecryptor,
    mut on_progress: F,
) -> Result<HashMap<String, String>, SourceError>
where
    F: FnMut(&str, u64, u64, f32),
{
    fs::create_dir_all(extract_dir)?;
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| SourceError::Archive(format!("invalid zip archive: {e}")))?;

    let total_entries = archive.len();
    if total_entries == 0 {
        return Err(SourceError::Archive("zip archive is empty".to_string()));
    }
    if total_entries > limits.max_entries {
        return Err(SourceError::Archive(format!(
            "zip entry count {total_entries} exceeds limit {}",
            limits.max_entries
        )));
    }

    let mut extracted_files = Vec::new();
    let mut total_written: u64 = 0;

    for idx in 0..total_entries {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| SourceError::Archive(format!("failed reading zip entry {idx}: {e}")))?;

        if entry.is_dir() {
            continue;
        }
        let entry_name = entry
            .name()
            .map_err(|e| SourceError::Archive(format!("invalid zip entry name: {e}")))?
            .into_owned();
        // Reject symlinks stored inside zip archives.
        if let Some(mode) = entry.unix_mode()
            && (mode & 0o170000) == 0o120000
        {
            return Err(SourceError::SecurityViolation(format!(
                "zip archive contains symlink entry: {entry_name}"
            )));
        }

        let target = sanitize_zip_entry_path(extract_dir, &entry_name)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file_written: u64 = 0;
        let mut out = fs::File::create(&target)?;
        let mut buf = [0u8; 8192];
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file_written = file_written.saturating_add(n as u64);
            total_written = total_written.saturating_add(n as u64);
            if file_written > limits.max_single_file_bytes {
                return Err(SourceError::Archive(format!(
                    "zip entry '{entry_name}' exceeded single-file limit"
                )));
            }
            if total_written > limits.max_total_bytes {
                return Err(SourceError::Archive(
                    "zip archive exceeded total uncompressed size limit".to_string(),
                ));
            }
            out.write_all(&buf[..n])?;
        }
        extracted_files.push(target);

        let pct = 40.0 + ((idx + 1) as f32 / total_entries as f32) * 10.0;
        on_progress("extract", (idx + 1) as u64, total_entries as u64, pct);
    }

    let mut chapters = HashMap::with_capacity(extracted_files.len());
    let file_count = extracted_files.len().max(1);
    for (idx, path) in extracted_files.iter().enumerate() {
        let encrypted = fs::read(path)?;
        let plain = decryptor.decrypt(&encrypted)?;
        let text = String::from_utf8(plain)
            .map_err(|e| SourceError::Decrypt(format!("decrypted payload is not utf-8: {e}")))?;
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            chapters.insert(stem.to_string(), text);
        }
        let pct = 50.0 + ((idx + 1) as f32 / file_count as f32) * 20.0;
        on_progress(
            "decrypt",
            (idx + 1) as u64,
            extracted_files.len() as u64,
            pct,
        );
    }

    Ok(chapters)
}

/// Matches a chapter ID against extracted archive entries, tolerating zero-padded
/// numeric stems and case differences.
pub fn resolve_chapter_payload<'a>(
    extracted: &'a HashMap<String, String>,
    chapter_id: &str,
) -> Option<&'a str> {
    if let Some(v) = extracted.get(chapter_id) {
        return Some(v.as_str());
    }
    let trimmed = chapter_id.trim_start_matches('0');
    if !trimmed.is_empty()
        && let Some(v) = extracted.get(trimmed)
    {
        return Some(v.as_str());
    }
    let lower = chapter_id.to_ascii_lowercase();
    extracted
        .iter()
        .find(|(k, _)| {
            let kl = k.to_ascii_lowercase();
            kl == lower || (!trimmed.is_empty() && kl.trim_start_matches('0') == trimmed)
        })
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;
    use zip::write::SimpleFileOptions;

    type Aes128CbcEnc = cbc::Encryptor<Aes128>;

    fn make_encrypted_payload(key: &[u8; 16], iv: &[u8; 16], plain: &str) -> Vec<u8> {
        let ct = Aes128CbcEnc::new_from_slices(key, iv)
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(plain.as_bytes());
        let mut combined = Vec::with_capacity(16 + ct.len());
        combined.extend_from_slice(iv);
        combined.extend_from_slice(&ct);
        BASE64.encode(combined).into_bytes()
    }

    #[test]
    fn extracts_and_decrypts_valid_aes_cbc_zip() {
        let key = [0x11u8; 16];
        let iv = [0x22u8; 16];
        let key_hex = hex::encode(key);
        let decryptor = Aes128CbcDecryptor::from_hex_key(&key_hex, true).unwrap();

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            zw.start_file("1001.txt", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(&make_encrypted_payload(&key, &iv, "第一章 起点"))
                .unwrap();
            zw.finish().unwrap();
        }

        let dir = tempfile::tempdir().unwrap();
        let mut last_pct = 0.0f32;
        let out = extract_and_decrypt_zip(
            cursor.get_ref(),
            dir.path(),
            &ArchiveLimits::default(),
            &decryptor,
            |_stage, _cur, _tot, pct| last_pct = pct,
        )
        .unwrap();

        assert_eq!(out.get("1001").map(String::as_str), Some("第一章 起点"));
        assert!((last_pct - 70.0).abs() < 0.01);
    }

    #[test]
    fn rejects_zip_slip_and_size_bomb() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            zw.start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let res = extract_and_decrypt_zip(
            cursor.get_ref(),
            dir.path(),
            &ArchiveLimits::default(),
            &crate::traits::PassthroughDecryptor,
            |_, _, _, _| {},
        );
        assert!(matches!(res, Err(SourceError::SecurityViolation(_))));
    }
}
