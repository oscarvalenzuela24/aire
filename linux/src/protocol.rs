//! Protocolo Aire v1: HTTP plano en LAN + descubrimiento mDNS `_aire._tcp`.
//! Debe coincidir con `ios/Aire/Model.swift`. Ver HANDOFF.md.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PORT: u16 = 53319;
pub const SERVICE_TYPE: &str = "_aire._tcp";
pub const PROTOCOL_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct FileMeta {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub platform: String,
}

impl Peer {
    pub fn id(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }
}

/// Oferta entrante que el servidor pasa a la UI para aceptar/rechazar.
pub struct OfferRequest {
    pub from: String,
    pub files: Vec<FileMeta>,
    pub reply: std::sync::mpsc::Sender<bool>,
}

pub type Tokens = Arc<Mutex<HashSet<(String, String)>>>; // (token, nombre)

pub fn token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = nanos ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9);
    let mut out = String::with_capacity(32);
    for _ in 0..32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(char::from_digit((x & 0xF) as u32, 16).unwrap());
    }
    out
}

/// Quita directorios y caracteres peligrosos de un nombre que llega por red.
pub fn sanitize(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_string();
    let clean: String = base
        .chars()
        .filter(|c| *c != '/' && *c != '\\' && !c.is_control())
        .collect();
    let clean = clean.trim().trim_matches('.');
    if clean.is_empty() {
        "archivo".into()
    } else {
        clean.chars().take(255).collect()
    }
}

pub fn received_dir() -> PathBuf {
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    let dir = base.join("Downloads").join("Aire");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let ext = Path::new(name)
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    for i in 1..1000 {
        let file = if ext.is_empty() {
            format!("{stem} ({i})")
        } else {
            format!("{stem} ({i}).{ext}")
        };
        let c = dir.join(&file);
        if !c.exists() {
            return c;
        }
    }
    candidate
}

pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((percent_decode(k), percent_decode(v)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_quita_rutas() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("a\\b\\foto.jpg"), "foto.jpg");
        assert_eq!(sanitize("..."), "archivo");
        assert_eq!(sanitize("mi foto 1.png"), "mi foto 1.png");
    }

    #[test]
    fn query_roundtrip() {
        let q = format!(
            "token={}&name={}",
            percent_encode("ab12"),
            percent_encode("mi foto (1).jpg")
        );
        let parsed: std::collections::HashMap<_, _> = parse_query(&q).into_iter().collect();
        assert_eq!(parsed["name"], "mi foto (1).jpg");
        assert_eq!(parsed["token"], "ab12");
    }
}
