use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::error::SourceError;

static RE_AUTH_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(authorization|cookie|set-cookie)\s*:\s*[^\r\n]+").unwrap());
static RE_PROXY_CRED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(https?|socks5h?)://([^:/@\s]+):([^@\s]+)@").unwrap());
static RE_SECRET_KV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(decrypt_key_hex|api_token|token|password|cookie)\s*["']?\s*[:=]\s*["']?([^"'\s,&;}]+)"#)
        .unwrap()
});

pub fn is_private_or_reserved_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                // CGNAT 100.64.0.0/10
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_private_or_reserved_ip(IpAddr::V4(v4)))
        }
    }
}

/// Validates an outbound HTTP(S) URL against SSRF rules.
/// When `allow_private_network` is `false`, loopback/private/link-local hosts are rejected.
pub fn validate_outbound_url(raw: &str, allow_private_network: bool) -> Result<Url, SourceError> {
    let url = Url::parse(raw)
        .map_err(|e| SourceError::InvalidInput(format!("invalid url '{raw}': {e}")))?;

    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(SourceError::SecurityViolation(format!(
                "disallowed URL scheme '{other}'"
            )));
        }
    }

    let Some(host) = url.host_str() else {
        return Err(SourceError::InvalidInput("URL missing host".to_string()));
    };

    if allow_private_network {
        return Ok(url);
    }

    let host_lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
    {
        return Err(SourceError::SecurityViolation(format!(
            "blocked loopback/local host '{host}'"
        )));
    }

    if let Ok(ip) = host_lower.parse::<IpAddr>() {
        if is_private_or_reserved_ip(ip) {
            return Err(SourceError::SecurityViolation(format!(
                "blocked private/reserved IP '{ip}'"
            )));
        }
        return Ok(url);
    }

    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = (host_lower.as_str(), port).to_socket_addrs() {
        for addr in addrs {
            if is_private_or_reserved_ip(addr.ip()) {
                return Err(SourceError::SecurityViolation(format!(
                    "host '{host}' resolved to blocked IP '{}'",
                    addr.ip()
                )));
            }
        }
    }

    Ok(url)
}

/// Validates a ZIP entry path to prevent Zip-Slip directory traversal attacks.
pub fn sanitize_zip_entry_path(dest_root: &Path, entry_name: &str) -> Result<PathBuf, SourceError> {
    if entry_name.contains('\0') {
        return Err(SourceError::SecurityViolation(
            "zip entry contains NUL byte".to_string(),
        ));
    }

    let normalized = entry_name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(SourceError::SecurityViolation(format!(
            "zip entry uses absolute path: {entry_name}"
        )));
    }

    let rel = Path::new(&normalized);
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.contains(':') {
                    return Err(SourceError::SecurityViolation(format!(
                        "zip entry contains drive/stream colon: {entry_name}"
                    )));
                }
                clean.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SourceError::SecurityViolation(format!(
                    "zip entry escapes target directory: {entry_name}"
                )));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(SourceError::SecurityViolation(
            "zip entry resolves to empty path".to_string(),
        ));
    }

    let joined = dest_root.join(&clean);
    if !joined.starts_with(dest_root) {
        return Err(SourceError::SecurityViolation(format!(
            "zip entry escapes destination root: {entry_name}"
        )));
    }
    Ok(joined)
}

/// Redacts sensitive headers, proxy credentials, tokens, cookies, and keys from log strings.
pub fn redact_sensitive(input: &str) -> String {
    let s = RE_AUTH_HEADER.replace_all(input, "$1: [REDACTED]");
    let s = RE_PROXY_CRED.replace_all(&s, "$1://$2:[REDACTED]@");
    RE_SECRET_KV.replace_all(&s, "$1=[REDACTED]").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_and_loopback_urls_when_disallowed() {
        assert!(validate_outbound_url("http://127.0.0.1:8080/a", false).is_err());
        assert!(validate_outbound_url("http://localhost/api", false).is_err());
        assert!(validate_outbound_url("http://169.254.169.254/latest", false).is_err());
        assert!(validate_outbound_url("http://10.0.0.5/", false).is_err());
        assert!(validate_outbound_url("http://[::1]:9000/", false).is_err());
        assert!(validate_outbound_url("file:///etc/passwd", true).is_err());
        assert!(validate_outbound_url("http://127.0.0.1:8080/a", true).is_ok());
        assert!(validate_outbound_url("https://example.com/book/1", false).is_ok());
    }

    #[test]
    fn prevents_zip_slip_variants() {
        let root = Path::new("/tmp/jnovel_extract");
        assert!(sanitize_zip_entry_path(root, "../evil.txt").is_err());
        assert!(sanitize_zip_entry_path(root, "a/../../evil.txt").is_err());
        assert!(sanitize_zip_entry_path(root, "/etc/passwd").is_err());
        assert!(sanitize_zip_entry_path(root, r"C:\Windows\win.ini").is_err());
        assert!(sanitize_zip_entry_path(root, r"..\evil.txt").is_err());
        assert!(sanitize_zip_entry_path(root, "sub/ch1.txt\0.jpg").is_err());

        let ok = sanitize_zip_entry_path(root, "chapters/0001.txt").unwrap();
        assert!(ok.starts_with(root));
        assert!(ok.ends_with("0001.txt"));
    }

    #[test]
    fn redacts_cookies_credentials_and_keys() {
        let raw = "Cookie: sid=abc123\nhttp://user:s3cr3t@127.0.0.1:7890 decrypt_key_hex=\"deadbeef\" token=xyz";
        let scrubbed = redact_sensitive(raw);
        assert!(!scrubbed.contains("abc123"));
        assert!(!scrubbed.contains("s3cr3t"));
        assert!(!scrubbed.contains("deadbeef"));
        assert!(!scrubbed.contains("xyz"));
        assert!(scrubbed.contains("[REDACTED]"));
    }
}
