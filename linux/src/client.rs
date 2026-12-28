//! Cliente HTTP mínimo (std::net) para hablar con otro Aire, sea iOS o Linux.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::protocol::{percent_encode, sanitize, Peer};

fn read_response(stream: &mut TcpStream) -> Result<(u16, Vec<u8>), String> {
    // Leer cabeceras hasta \r\n\r\n
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("conexión cerrada".into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 64 * 1024 {
            return Err("cabeceras demasiado grandes".into());
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut length: Option<usize> = None;
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().ok();
            }
        }
    }
    let mut body = buf[header_end..].to_vec();
    if let Some(len) = length {
        while body.len() < len {
            let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
    }
    Ok((status, body))
}

fn request(
    peer: &Peer,
    method: &str,
    path: &str,
    body: &[u8],
    content_type: Option<&str>,
) -> Result<(u16, Vec<u8>), String> {
    let mut stream = TcpStream::connect((peer.address.as_str(), peer.port))
        .map_err(|e| format!("sin conexión con {}: {e}", peer.name))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(300)))
        .ok();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nContent-Length: {}\r\nConnection: close\r\n",
        peer.address,
        peer.port,
        body.len()
    );
    if let Some(ct) = content_type {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())?;
    read_response(&mut stream)
}

pub fn info(peer: &Peer) -> Result<serde_json::Value, String> {
    let (status, body) = request(peer, "GET", "/info", &[], None)?;
    if status != 200 {
        return Err(format!("{status} en /info"));
    }
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

pub fn send_files<F>(
    peer: &Peer,
    from_name: &str,
    paths: &[std::path::PathBuf],
    mut progress: F,
) -> Result<usize, String>
where
    F: FnMut(String),
{
    let mut metas = Vec::new();
    for p in paths {
        let name = sanitize(&p.file_name().unwrap_or_default().to_string_lossy());
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        metas.push((p.clone(), name, size));
    }
    let offer = serde_json::json!({
        "from": from_name,
        "files": metas.iter().map(|(_, n, s)| serde_json::json!({"name": n, "size": s})).collect::<Vec<_>>(),
    });
    let (status, body) = request(
        peer,
        "POST",
        "/offer",
        offer.to_string().as_bytes(),
        Some("application/json"),
    )?;
    if status != 200 {
        return Err(format!("{} rechazó la oferta (HTTP {status})", peer.name));
    }
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let tok = value["token"].as_str().unwrap_or("").to_string();
    let accepted: Vec<String> = value["accepted"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if tok.is_empty() || accepted.is_empty() {
        return Err(format!("{} no aceptó ningún archivo", peer.name));
    }

    let mut sent = 0;
    for (path, name, _) in &metas {
        if !accepted.iter().any(|a| a == name) {
            progress(format!("Omitido (no aceptado): {name}"));
            continue;
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        let url_path = format!(
            "/upload?token={}&name={}",
            percent_encode(&tok),
            percent_encode(name)
        );
        progress(format!("Subiendo {name}…"));
        let (status, _) = request(peer, "PUT", &url_path, &data, Some("application/octet-stream"))?;
        if status != 201 {
            return Err(format!("falló la subida de {name} (HTTP {status})"));
        }
        sent += 1;
        let _ = Path::new(path);
        progress(format!("Enviado: {name}"));
    }
    Ok(sent)
}
