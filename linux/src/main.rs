//! Aire en Linux. `aire` abre la ventana; `aire --servidor` solo recibe.
//! `--name "Mi PC"` cambia el nombre anunciado por mDNS.

mod client;
mod discovery;
mod protocol;
mod server;
mod ui;

use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let name = args
        .windows(2)
        .find(|w| w[0] == "--name")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| format!("Linux ({})", discovery::hostname()));
    let headless = args.iter().any(|a| a == "--servidor");

    let (peer_tx, peer_rx) = mpsc::channel();
    let (manual_tx, manual_rx) = mpsc::channel();
    let (offer_tx, offer_rx) = mpsc::channel();

    {
        let tx = peer_tx.clone();
        let n = name.clone();
        thread::spawn(move || discovery::run(n, tx));
    }

    let server_handle = Arc::new(server::ServerHandle {
        name: name.clone(),
        offers: if headless { None } else { Some(offer_tx) },
    });
    {
        let handle = server_handle.clone();
        thread::spawn(move || server::run(handle));
    }

    if headless {
        eprintln!("Aire recibiendo en el puerto {} como «{name}» (Ctrl+C para salir)", protocol::PORT);
        loop {
            thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    ui::run(ui::Channels {
        peers: peer_rx,
        manual: manual_rx,
        offers: offer_rx,
        device_name: name,
    });
    let _ = manual_tx;
}
