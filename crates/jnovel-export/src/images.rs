use sha1::{Digest, Sha1};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedImageFormat {
    Jpeg,
    Png,
    Gif,
    Webp,
    UnsupportedHeic,
    Unknown,
}

impl DetectedImageFormat {
    pub fn media_type(self) -> Option<&'static str> {
        match self {
            Self::Jpeg => Some("image/jpeg"),
            Self::Png => Some("image/png"),
            Self::Gif => Some("image/gif"),
            Self::Webp => Some("image/webp"),
            Self::UnsupportedHeic | Self::Unknown => None,
        }
    }

    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::Jpeg => Some("jpg"),
            Self::Png => Some("png"),
            Self::Gif => Some("gif"),
            Self::Webp => Some("webp"),
            Self::UnsupportedHeic | Self::Unknown => None,
        }
    }
}

pub fn sniff_image_format(bytes: &[u8]) -> DetectedImageFormat {
    if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        return DetectedImageFormat::Jpeg;
    }
    if bytes.len() >= 8 && bytes[0..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        return DetectedImageFormat::Png;
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return DetectedImageFormat::Gif;
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return DetectedImageFormat::Webp;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if matches!(brand, b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1") {
            return DetectedImageFormat::UnsupportedHeic;
        }
    }
    DetectedImageFormat::Unknown
}

#[derive(Debug, Clone)]
pub struct ImageAsset {
    pub file_name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// Builds a deduplicated SHA-1-named image asset, skipping HEIC/HEIF or unknown formats.
/// Optionally downscales images exceeding `max_dimension`.
pub fn prepare_image_asset(raw: &[u8], max_dimension: Option<u32>) -> Option<ImageAsset> {
    let fmt = sniff_image_format(raw);
    let media_type = fmt.media_type()?;
    let ext = fmt.extension()?;

    let final_bytes = if let Some(max_dim) = max_dimension
        && fmt != DetectedImageFormat::Gif
        && let Ok(img) = image::load_from_memory(raw)
        && (img.width() > max_dim || img.height() > max_dim)
    {
        let resized = img.thumbnail(max_dim, max_dim);
        let mut buf = std::io::Cursor::new(Vec::new());
        let out_fmt = match fmt {
            DetectedImageFormat::Png => image::ImageFormat::Png,
            _ => image::ImageFormat::Jpeg,
        };
        if resized.write_to(&mut buf, out_fmt).is_ok() {
            buf.into_inner()
        } else {
            raw.to_vec()
        }
    } else {
        raw.to_vec()
    };

    let hash = hex::encode(Sha1::digest(&final_bytes));
    Some(ImageAsset {
        file_name: format!("{hash}.{ext}"),
        media_type: media_type.to_string(),
        bytes: final_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_magic_bytes_and_skips_heic() {
        assert_eq!(
            sniff_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]),
            DetectedImageFormat::Jpeg
        );
        assert_eq!(
            sniff_image_format(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]),
            DetectedImageFormat::Png
        );
        assert_eq!(
            sniff_image_format(b"\0\0\0\x18ftypheic"),
            DetectedImageFormat::UnsupportedHeic
        );
        assert!(prepare_image_asset(b"\0\0\0\x18ftypheic", None).is_none());
    }
}
