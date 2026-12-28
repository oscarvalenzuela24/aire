//! Anuncio y búsqueda mDNS (`_aire._tcp`) con mdns-sd.

use std::sync::mpsc::Sender;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::protocol::{Peer, PORT, SERVICE_TYPE};

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "linux".into())
}

fn instance_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join("-")
}

/// Registra este equipo y busca otros. Envía la lista completa en cada cambio.
pub fn run(name: String, tx: Sender<Vec<Peer>>) {
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Aire: mDNS no disponible: {e}");
            return;
        }
    };

    let host = format!("{}.local.", instance_name(&hostname()));
    let instance = instance_name(&name);
    let props: std::collections::HashMap<String, String> = [
        ("name".to_string(), name.clone()),
        ("platform".to_string(), "linux".to_string()),
        ("version".to_string(), "1".to_string()),
    ]
    .into_iter()
    .collect();
    if let Ok(info) = ServiceInfo::new(SERVICE_TYPE, &instance, &host, (), PORT, Some(props)) {
        if let Err(e) = daemon.register(info) {
            eprintln!("Aire: no pude anunciar el servicio: {e}");
        }
    }

    let receiver = match daemon.browse(SERVICE_TYPE) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Aire: no pude buscar dispositivos: {e}");
            return;
        }
    };

    let mut peers: Vec<Peer> = Vec::new();
    loop {
        let event = match receiver.recv() {
            Ok(e) => e,
            Err(_) => break,
        };
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let peer_name = info
                    .get_property_val_str("name")
                    .map(str::to_string)
                    .unwrap_or_else(|| info.get_fullname().to_string());
                if peer_name == name || peer_name.contains(&instance) && info.get_port() == PORT {
                    // Puede sernosotros mismos: lo filtramos también por puerto/nombre en la UI.
                    if peer_name == name {
                        continue;
                    }
                }
                let address = info
                    .get_addresses()
                    .iter()
                    .next()
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                if address.is_empty() {
                    continue;
                }
                let peer = Peer {
                    name: peer_name,
                    address,
                    port: info.get_port(),
                    platform: info
                        .get_property_val_str("platform")
                        .unwrap_or("?")
                        .to_string(),
                };
                if !peers.iter().any(|p| p.id() == peer.id()) {
                    peers.push(peer);
                }
                let _ = tx.send(peers.clone());
            }
            ServiceEvent::ServiceRemoved(_, fullname) => {
                peers.retain(|p| !fullname.contains(&p.name));
                let _ = tx.send(peers.clone());
            }
            _ => {}
        }
    }
}
