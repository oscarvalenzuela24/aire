//! Servidor HTTP que recibe archivos (tiny_http, un hilo por petición).

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tiny_http::{Header, Response, Server};

use crate::protocol::{
    parse_query, percent_decode, received_dir, sanitize, token, unique_path, FileMeta,
    OfferRequest, Tokens, PORT, PROTOCOL_VERSION,
};

pub struct ServerHandle {
    pub name: String,
    /// Si hay canal, la UI decide; si es None (--servidor), se acepta todo.
    pub offers: Option<Sender<OfferRequest>>,
}

fn json_response(status: u16, body: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let header = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    Response::from_string(body)
        .with_status_code(status)
        .with_header(header)
}

fn read_body(request: &mut tiny_http::Request) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = request.as_reader().read_to_end(&mut buf);
    buf
}

pub fn run(handle: Arc<ServerHandle>) {
    let server = match Server::http(("0.0.0.0", PORT)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Aire: no pude abrir el puerto {PORT}: {e}");
            return;
        }
    };
    let server = Arc::new(server);
    let tokens: Tokens = Arc::new(Mutex::new(Default::default()));

    for request in server.incoming_requests() {
        let handle = handle.clone();
        let tokens = tokens.clone();
        thread::spawn(move || {
            let mut request = request;
            let url = request.url().to_string();
            let (path, query) = match url.split_once('?') {
                Some((p, q)) => (p.to_string(), q.to_string()),
                None => (url.clone(), String::new()),
            };
            let params: std::collections::HashMap<_, _> =
                parse_query(&query).into_iter().collect();

            let response = match (request.method().as_str(), path.as_str()) {
                ("GET", "/info") => json_response(
                    200,
                    &serde_json::json!({
                        "name": handle.name,
                        "platform": "linux",
                        "version": PROTOCOL_VERSION,
                        "port": PORT,
                    })
                    .to_string(),
                ),
                ("POST", "/offer") => {
                    let body = read_body(&mut request);
                    let value: serde_json::Value = match serde_json::from_slice(&body) {
                        Ok(v) => v,
                        Err(_) => {
                            return respond(
                                request,
                                json_response(400, "{\"error\":\"bad offer\"}"),
                            )
                        }
                    };
                    let from = value["from"].as_str().unwrap_or("dispositivo").to_string();
                    let files: Vec<FileMeta> = value["files"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .map(|f| FileMeta {
                                    name: sanitize(f["name"].as_str().unwrap_or("archivo")),
                                    size: f["size"].as_u64().unwrap_or(0),
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    let accepted = match &handle.offers {
                        Some(tx) => {
                            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                            let sent = tx.send(OfferRequest {
                                from: from.clone(),
                                files: files.clone(),
                                reply: reply_tx,
                            });
                            sent.is_ok()
                                && reply_rx.recv_timeout(Duration::from_secs(90)).unwrap_or(false)
                        }
                        None => true,
                    };

                    if accepted {
                        let tok = token();
                        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
                        let mut guard = tokens.lock().unwrap();
                        for n in &names {
                            guard.insert((tok.clone(), n.clone()));
                        }
                        drop(guard);
                        json_response(
                            200,
                            &serde_json::json!({"token": tok, "accepted": names}).to_string(),
                        )
                    } else {
                        json_response(403, "{\"token\":\"\",\"accepted\":[]}")
                    }
                }
                ("PUT", "/upload") => {
                    let tok = params.get("token").cloned().unwrap_or_default();
                    let name = sanitize(&params.get("name").cloned().unwrap_or_default());
                    // El emisor puede no codificar: el nombre también puede venir crudo.
                    let name = if name.is_empty() {
                        sanitize(&percent_decode(&query))
                    } else {
                        name
                    };
                    let allowed = tokens
                        .lock()
                        .unwrap()
                        .contains(&(tok.clone(), name.clone()));
                    if !allowed {
                        return respond(request, json_response(403, "{\"error\":\"no token\"}"));
                    }
                    let body = read_body(&mut request);
                    let path = unique_path(&received_dir(), &name);
                    match std::fs::write(&path, &body) {
                        Ok(()) => {
                            tokens.lock().unwrap().remove(&(tok, name));
                            json_response(201, "{\"ok\":true}")
                        }
                        Err(e) => {
                            json_response(500, &serde_json::json!({"error": e.to_string()}).to_string())
                        }
                    }
                }
                _ => json_response(404, "{\"error\":\"not found\"}"),
            };
            respond(request, response);
        });
    }
}

fn respond(
    request: tiny_http::Request,
    response: Response<std::io::Cursor<Vec<u8>>>,
) {
    let _ = request.respond(response);
}
