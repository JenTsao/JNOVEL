// Clean-room parallel best-cover selector inspired by CoverUpdater.java.
// Fetches candidate cover URLs concurrently (SSRF-guarded, size-capped) and selects
// the highest-resolution valid image without copying any third-party source code.

use std::io::Cursor;

use futures_util::stream::{self, StreamExt};
use jnovel_core::{HttpClient, HttpClientConfig, RequestCtx};
use serde::{Deserialize, Serialize};

const MAX_COVER_CANDIDATES: usize = 8;
const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverCandidateResult {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub area: u64,
    pub byte_len: usize,
}

pub fn sniff_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // Fast header-only dimension parsing for PNG/JPEG/GIF/WEBP without full decode.
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() > 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        return parse_jpeg_dimensions(bytes);
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return parse_webp_dimensions(bytes);
    }
    let _ = Cursor::new(bytes);
    None
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        i += 2;
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        ) && seg_len >= 7
        {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += seg_len;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let chunk = &bytes[12..16];
    if chunk == b"VP8X" && bytes.len() >= 30 {
        let w = (bytes[24] as u32) | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16);
        let h = (bytes[27] as u32) | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16);
        return Some((w + 1, h + 1));
    }
    if chunk == b"VP8 " && bytes.len() >= 30 {
        let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
        let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    None
}

/// Fetches up to 8 candidate cover URLs concurrently and returns the highest-resolution valid cover.
pub async fn select_best_cover(
    candidates: &[String],
    ctx: &RequestCtx,
) -> Option<CoverCandidateResult> {
    let client = HttpClient::new(HttpClientConfig {
        timeout_ms: ctx.timeout_ms.clamp(2_000, 10_000),
        max_retries: 1,
        proxy_url: ctx.proxy_url.clone(),
        allow_private_network: ctx.allow_private_network,
        ..HttpClientConfig::default()
    })
    .ok()?;

    let unique: Vec<String> = {
        let mut seen = std::collections::HashSet::new();
        candidates
            .iter()
            .map(|u| u.trim())
            .filter(|u| !u.is_empty() && seen.insert(*u))
            .take(MAX_COVER_CANDIDATES)
            .map(ToString::to_string)
            .collect()
    };

    let fetched: Vec<CoverCandidateResult> = stream::iter(unique.into_iter().map(|url| {
        let c = client.clone();
        async move {
            let bytes = c.fetch_bytes(&url, MAX_COVER_BYTES, None).await.ok()?;
            let (width, height) = sniff_image_dimensions(&bytes)?;
            Some(CoverCandidateResult {
                url,
                width,
                height,
                area: u64::from(width) * u64::from(height),
                byte_len: bytes.len(),
            })
        }
    }))
    .buffer_unordered(4)
    .filter_map(|item| async move { item })
    .collect()
    .await;

    fetched.into_iter().max_by_key(|c| (c.area, c.byte_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_png_and_gif_header_dimensions() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        png.extend_from_slice(&600u32.to_be_bytes());
        png.extend_from_slice(&800u32.to_be_bytes());
        assert_eq!(sniff_image_dimensions(&png), Some((600, 800)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&480u16.to_le_bytes());
        assert_eq!(sniff_image_dimensions(&gif), Some((320, 480)));
    }
}
