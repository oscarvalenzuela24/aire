//! Ventana GTK4: lista de dispositivos, zona de caída y animación de envío.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

use crate::client;
use crate::protocol::{OfferRequest, Peer, PORT};

pub struct Channels {
    pub peers: Receiver<Vec<Peer>>,
    pub manual: Receiver<Peer>,
    pub offers: Receiver<OfferRequest>,
    pub device_name: String,
}

fn files_of(list: &gtk4::gdk::FileList) -> Vec<PathBuf> {
    list.files()
        .iter()
        .filter_map(|file| file.path())
        .collect()
}

/// El FileDialog devuelve un ListModel de gio::File, no un gdk::FileList.
fn paths_of_model(model: &impl IsA<gio::ListModel>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for i in 0..model.n_items() {
        if let Some(file) = model.item(i).and_downcast::<gio::File>() {
            if let Some(path) = file.path() {
                out.push(path);
            }
        }
    }
    out
}

pub fn run(channels: Channels) {
    let app = gtk4::Application::builder()
        .application_id("com.oscarvalenzuela24.aire")
        .build();

    let peers_rx = Arc::new(Mutex::new(channels.peers));
    let _manual_rx = Arc::new(Mutex::new(channels.manual));
    let offers_rx = Arc::new(Mutex::new(channels.offers));
    let device_name = channels.device_name.clone();

    app.connect_activate(move |app| {
        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("Aire")
            .default_width(780)
            .default_height(520)
            .build();

        let peers_state: Arc<Mutex<Vec<Peer>>> = Arc::new(Mutex::new(Vec::new()));
        let selected: Arc<Mutex<Option<Peer>>> = Arc::new(Mutex::new(None));
        let (progress_tx, progress_rx) = std::sync::mpsc::channel::<String>();
        let progress_rx = Arc::new(Mutex::new(progress_rx));

        let header = gtk4::HeaderBar::new();
        header.set_title_widget(Some(&gtk4::Label::new(Some(&format!("Aire · {device_name}")))));
        window.set_titlebar(Some(&header));

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window.set_child(Some(&root));

        let main_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        main_box.set_margin_start(12);
        main_box.set_margin_end(12);
        main_box.set_margin_top(12);
        main_box.set_margin_bottom(12);
        root.append(&main_box);

        // --- Izquierda: dispositivos ---
        let side = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        side.set_size_request(220, -1);
        side.append(&gtk4::Label::builder().label("Dispositivos cerca").halign(gtk4::Align::Start).build());
        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Single);
        let scroll = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .build();
        side.append(&scroll);

        let ip_entry = gtk4::Entry::builder()
            .placeholder_text("IP manual (192.168.1.x)")
            .build();
        let ip_button = gtk4::Button::with_label("Añadir por IP");
        side.append(&ip_entry);
        side.append(&ip_button);
        main_box.append(&side);

        // --- Derecha: zona de caída ---
        let right = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        right.set_hexpand(true);
        main_box.append(&right);

        let overlay = gtk4::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        right.append(&overlay);

        let drop_label = gtk4::Label::builder()
            .label("Arrastra archivos aquí\n(o pulsa Elegir archivos)\n\nSe enviarán al dispositivo marcado a la izquierda")
            .justify(gtk4::Justification::Center)
            .wrap(true)
            .build();
        let drop_frame = gtk4::Frame::new(None);
        drop_frame.set_child(Some(&drop_label));
        drop_frame.set_hexpand(true);
        drop_frame.set_vexpand(true);
        overlay.set_child(Some(&drop_frame));

        // Miniatura que "vuela" hacia la derecha al enviar.
        let fly_pic = gtk4::Image::from_icon_name("text-x-generic-symbolic");
        fly_pic.set_pixel_size(48);
        fly_pic.set_halign(gtk4::Align::Start);
        fly_pic.set_valign(gtk4::Align::Start);
        fly_pic.set_margin_start(16);
        fly_pic.set_margin_top(16);
        fly_pic.set_visible(false);
        overlay.add_overlay(&fly_pic);

        let pick_button = gtk4::Button::with_label("Elegir archivos…");
        right.append(&pick_button);

        let dest_label = gtk4::Label::builder()
            .label("Destino: ninguno todavía")
            .halign(gtk4::Align::Start)
            .wrap(true)
            .build();
        right.append(&dest_label);

        let status = gtk4::Label::builder()
            .label("Buscando dispositivos en esta red…")
            .halign(gtk4::Align::Start)
            .wrap(true)
            .build();
        root.append(&status);
        status.set_margin_start(12);
        status.set_margin_bottom(10);

        // Actualiza la marca del destino.
        let refresh_dest = {
            let selected = selected.clone();
            let dest_label = dest_label.clone();
            move || {
                let guard = selected.lock().unwrap();
                let text = match &*guard {
                    Some(p) => format!("Destino: {} ({})", p.name, p.address),
                    None => "Destino: ninguno todavía".to_string(),
                };
                dest_label.set_text(&text);
            }
        };
        let refresh_dest: Rc<dyn Fn()> = Rc::new(refresh_dest);

        list.connect_row_selected({
            let peers_state = peers_state.clone();
            let selected = selected.clone();
            let refresh_dest = refresh_dest.clone();
            move |_, row| {
                if let Some(row) = row {
                    let peers = peers_state.lock().unwrap();
                    if let Some(peer) = peers.get(row.index() as usize) {
                        *selected.lock().unwrap() = Some(peer.clone());
                        refresh_dest();
                    }
                }
            }
        });

        // IP manual: pregunta /info y, si contesta, lo mete en la lista.
        let manual_tx = {
            // Canal hacia el poller de abajo a través de un Arc compartido.
            Arc::new(Mutex::new(Vec::<Peer>::new()))
        };
        ip_button.connect_clicked({
            let ip_entry = ip_entry.clone();
            let manual_tx = manual_tx.clone();
            let progress_tx = progress_tx.clone();
            move |_| {
                let text = ip_entry.text().trim().to_string();
                if text.is_empty() {
                    return;
                }
                let manual_tx = manual_tx.clone();
                let progress_tx = progress_tx.clone();
                std::thread::spawn(move || {
                    let probe = Peer {
                        name: text.clone(),
                        address: text.clone(),
                        port: PORT,
                        platform: "?".into(),
                    };
                    match client::info(&probe) {
                        Ok(value) => {
                            let peer = Peer {
                                name: value["name"].as_str().unwrap_or(&text).to_string(),
                                address: text,
                                port: PORT,
                                platform: value["platform"]
                                    .as_str()
                                    .unwrap_or("aire")
                                    .to_string(),
                            };
                            manual_tx.lock().unwrap().push(peer);
                        }
                        Err(e) => {
                            let _ = progress_tx.send(format!("Sin respuesta de esa IP: {e}"));
                        }
                    }
                });
            }
        });

        // Función de envío compartida (drop y botón).
        let do_send: Rc<dyn Fn(Vec<PathBuf>)> = {
            let selected = selected.clone();
            let status = status.clone();
            let device_name = device_name.clone();
            let progress_tx = progress_tx.clone();
            let fly_pic = fly_pic.clone();
            let refresh_dest = refresh_dest.clone();
            Rc::new(move |paths: Vec<PathBuf>| {
                let peer = selected.lock().unwrap().clone();
                let Some(peer) = peer else {
                    status.set_text("Marca primero un dispositivo de la izquierda.");
                    refresh_dest();
                    return;
                };
                status.set_text(&format!("Enviando a {}…", peer.name));
                // Animación: la miniatura vuela a la derecha.
                fly_pic.set_visible(true);
                fly_pic.set_margin_start(16);
                let pic = fly_pic.clone();
                glib::timeout_add_local(Duration::from_millis(16), move || {
                    let x = pic.margin_start() + 22;
                    pic.set_margin_start(x);
                    if x > 420 {
                        pic.set_visible(false);
                        pic.set_margin_start(16);
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
                let progress_tx = progress_tx.clone();
                let device_name = device_name.clone();
                std::thread::spawn(move || {
                    let tx = progress_tx.clone();
                    let result = client::send_files(&peer, &device_name, &paths, move |msg| {
                        let _ = tx.send(msg);
                    });
                    let text = match result {
                        Ok(n) => format!("Listo: {n} archivo(s) enviados a {}", peer.name),
                        Err(e) => format!("Fallo: {e}"),
                    };
                    let _ = progress_tx.send(text);
                });
            })
        };

        // Soltar archivos desde Nautilus u otro gestor.
        let drop_target =
            gtk4::DropTarget::new(gtk4::gdk::FileList::static_type(), gtk4::gdk::DragAction::COPY);
        drop_target.connect_drop({
            let do_send = do_send.clone();
            move |_, value: &glib::Value, _, _| {
                let Ok(list) = value.get::<gtk4::gdk::FileList>() else {
                    return false;
                };
                let paths = files_of(&list);
                if paths.is_empty() {
                    return false;
                }
                do_send(paths);
                true
            }
        });
        drop_frame.add_controller(drop_target);

        pick_button.connect_clicked({
            let window = window.clone();
            let do_send = do_send.clone();
            move |_| {
                let dialog = gtk4::FileDialog::builder().title("Elige archivos para enviar").build();
                dialog.open_multiple(Some(&window), gtk4::gio::Cancellable::NONE, {
                    let do_send = do_send.clone();
                    move |result| {
                        if let Ok(list) = result {
                            let paths = paths_of_model(&list);
                            if !paths.is_empty() {
                                do_send(paths);
                            }
                        }
                    }
                });
            }
        });

        // Poller: descubiertos, IP manual, ofertas entrantes y progreso.
        glib::timeout_add_local(Duration::from_millis(150), {
            let peers_rx = peers_rx.clone();
            let offers_rx = offers_rx.clone();
            let progress_rx = progress_rx.clone();
            let peers_state = peers_state.clone();
            let manual_tx = manual_tx.clone();
            let list = list.clone();
            let window = window.clone();
            let status = status.clone();
            let refresh_dest = refresh_dest.clone();
            move || {
                // Progreso de envíos.
                if let Ok(rx) = progress_rx.try_lock() {
                    while let Ok(msg) = rx.try_recv() {
                        status.set_text(&msg);
                    }
                }
                // Peers de mDNS.
                let mut changed = false;
                if let Ok(rx) = peers_rx.try_lock() {
                    while let Ok(found) = rx.try_recv() {
                        let mut guard = peers_state.lock().unwrap();
                        for p in found {
                            if !guard.iter().any(|q| q.id() == p.id()) {
                                guard.push(p);
                                changed = true;
                            }
                        }
                    }
                }
                // Peers por IP manual.
                {
                    let mut queued = manual_tx.lock().unwrap();
                    if !queued.is_empty() {
                        let mut guard = peers_state.lock().unwrap();
                        for p in queued.drain(..) {
                            if !guard.iter().any(|q| q.id() == p.id()) {
                                guard.push(p);
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    let peers = peers_state.lock().unwrap().clone();
                    while let Some(child) = list.first_child() {
                        list.remove(&child);
                    }
                    for peer in &peers {
                        let icon = if peer.platform == "ios" {
                            "iphone"
                        } else {
                            "computer-symbolic"
                        };
                        let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                        let img = gtk4::Image::from_icon_name(icon)
                            .downcast::<gtk4::Image>()
                            .unwrap_or_else(|_| gtk4::Image::new());
                        let labels = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
                        labels.append(
                            &gtk4::Label::builder()
                                .label(&peer.name)
                                .halign(gtk4::Align::Start)
                                .build(),
                        );
                        labels.append(
                            &gtk4::Label::builder()
                                .label(&format!("{}:{}", peer.address, peer.port))
                                .halign(gtk4::Align::Start)
                                .build(),
                        );
                        row_box.append(&img);
                        row_box.append(&labels);
                        list.append(&row_box);
                    }
                    if !peers.is_empty() {
                        status.set_text(&format!("{} dispositivo(s) cerca", peers.len()));
                    }
                    refresh_dest();
                }
                // Ofertas entrantes: diálogo Aceptar/Rechazar.
                let offer = offers_rx
                    .try_lock()
                    .ok()
                    .and_then(|rx| rx.try_recv().ok());
                if let Some(offer) = offer {
                    let names: Vec<String> = offer
                        .files
                        .iter()
                        .map(|f| format!("{} ({})", f.name, f.size))
                        .collect();
                    let dialog = gtk4::AlertDialog::builder()
                        .message("Recibir archivos")
                        .detail(&format!(
                            "{} quiere enviarte:\n{}",
                            offer.from,
                            names.join("\n")
                        ))
                        .buttons(["Rechazar", "Aceptar"])
                        .default_button(1)
                        .build();
                    let reply = offer.reply.clone();
                    dialog.choose(
                        Some(&window),
                        gtk4::gio::Cancellable::NONE,
                        move |result| {
                            let accept = matches!(result, Ok(i) if i == 1);
                            let _ = reply.send(accept);
                        },
                    );
                }
                glib::ControlFlow::Continue
            }
        });

        window.present();
    });

    app.run();
}
