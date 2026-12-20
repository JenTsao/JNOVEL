use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use jnovel_core::{SourceError, now_ms};

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Converts an arbitrary title or label into a safe cross-platform filesystem name.
pub fn safe_fs_name(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => out.push('_'),
            _ => out.push(ch),
        }
    }

    let trimmed = out.trim().trim_end_matches(['.', ' ']);
    let limited: String = trimmed.chars().take(max_chars.max(1)).collect();
    let final_trim = limited.trim().trim_end_matches(['.', ' ']);
    if final_trim.is_empty() {
        return "untitled".to_string();
    }

    let stem = final_trim
        .split('.')
        .next()
        .unwrap_or(final_trim)
        .to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        format!("_{final_trim}")
    } else {
        final_trim.to_string()
    }
}

/// Archives an existing file or directory into a sibling `olds/` folder before overwriting.
pub fn archive_existing_output(target: &Path) -> Result<Option<PathBuf>, SourceError> {
    if !target.exists() {
        return Ok(None);
    }
    let Some(parent) = target.parent() else {
        return Ok(None);
    };
    let olds_dir = parent.join("olds");
    fs::create_dir_all(&olds_dir)?;

    let ts = now_ms();
    let archived_name = if let Some(ext) = target.extension().and_then(|e| e.to_str()) {
        let stem = target
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "book".to_string());
        format!("{stem}.{ts}.{ext}")
    } else {
        let name = target
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "book".to_string());
        format!("{name}.{ts}")
    };

    let dest = olds_dir.join(archived_name);
    fs::rename(target, &dest)?;
    Ok(Some(dest))
}

/// Opens a buffered `<target>.part` writer for streaming large outputs (EPUB / HTML ZIP)
/// directly to disk without buffering the entire archive in RAM.
pub fn begin_atomic_write(target: &Path) -> Result<(PathBuf, BufWriter<fs::File>), SourceError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let part_name = format!(
        ".{}.part",
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output".to_string())
    );
    let part_path = target.with_file_name(part_name);
    let file = fs::File::create(&part_path)?;
    Ok((part_path, BufWriter::with_capacity(64 * 1024, file)))
}

/// Flushes, fsyncs, and atomically moves a completed `.part` file into `target`.
pub fn commit_atomic_write(
    part_path: &Path,
    mut writer: BufWriter<fs::File>,
    target: &Path,
) -> Result<(), SourceError> {
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    if fs::rename(part_path, target).is_err() {
        if target.exists() {
            let _ = fs::remove_file(target);
        }
        fs::rename(part_path, target)?;
    }
    Ok(())
}

/// Writes bytes to `<target>.part` first and atomically renames into place.
pub fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    let (part_path, mut writer) = begin_atomic_write(target)?;
    writer.write_all(bytes)?;
    commit_atomic_write(&part_path, writer, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_illegal_chars_and_reserved_names() {
        assert_eq!(
            safe_fs_name("a/b\\c:d*e?f\"g<h>i|j. ", 100),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(safe_fs_name("CON", 100), "_CON");
        assert_eq!(safe_fs_name("nul.txt", 100), "_nul.txt");
        assert_eq!(safe_fs_name("   ...  ", 100), "untitled");
        assert_eq!(safe_fs_name("一二三四五六", 4), "一二三四");
    }

    #[test]
    fn atomic_write_and_archive_work() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("book.epub");
        write_bytes_atomic(&file, b"v1").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"v1");

        let archived = archive_existing_output(&file).unwrap().unwrap();
        assert!(archived.exists());
        assert!(!file.exists());
        assert_eq!(fs::read(&archived).unwrap(), b"v1");
    }
}
