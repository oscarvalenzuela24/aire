import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct ContentView: View {
    @State private var model = AireModel()
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var photoItems: [PhotosPickerItem] = []
    @State private var nameDraft = ""

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                header
                Divider()
                HStack(alignment: .top, spacing: 0) {
                    tray
                    Divider()
                    devices
                        .frame(width: 150)
                }
                logBar
            }
            .navigationTitle("Aire")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Fotos") { pickingPhotos = true }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Archivos") { pickingFiles = true }
                }
            }
        }
        .task { model.start(); nameDraft = model.deviceName }
        .photosPicker(isPresented: $pickingPhotos, selection: $photoItems, matching: .any(of: [.images, .videos]))
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.data, .image, .movie],
                      allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { urls.forEach(model.importFile) }
        }
        .onChange(of: photoItems) { _, items in
            Task {
                for item in items {
                    if let data = try? await item.loadTransferable(type: Data.self) {
                        let name = item.itemIdentifier ?? "foto-\(Int.random(in: 0...99999)).jpg"
                        model.importData(data, suggestedName: name.contains(".") ? name : "\(name).jpg")
                    }
                }
                photoItems = []
            }
        }
        .sheet(item: sheetBinding) { offer in
            VStack(alignment: .leading, spacing: 16) {
                Text("Recibir archivos").font(.title2.bold())
                Text("\(offer.from) quiere enviarte:")
                ForEach(offer.files, id: \.name) { file in
                    Label("\(file.name)  (\(humanSize(file.size)))", systemImage: "doc")
                }
                HStack {
                    Button("Rechazar", role: .destructive) { model.answerOffer(false) }
                    Spacer()
                    Button("Aceptar") { model.answerOffer(true) }
                        .buttonStyle(.borderedProminent)
                }
            }
            .padding()
            .presentationDetents([.medium])
        }
    }

    private var sheetBinding: Binding<Offer?> {
        Binding(get: { model.pendingOffer }, set: { _ in })
    }

    private var header: some View {
        HStack {
            TextField("Nombre de este iPhone", text: $nameDraft)
                .textFieldStyle(.roundedBorder)
                .onSubmit { model.saveName(nameDraft) }
            Text("· \(modelpeersText)")
                .foregroundStyle(.secondary)
                .font(.callout)
        }
        .padding(12)
    }

    private var modelpeersText: String {
        model.peers.isEmpty ? "sin dispositivos cerca" : "\(model.peers.count) cerca"
    }

    private var tray: some View {
        Group {
            if model.tray.isEmpty {
                ContentUnavailableView {
                    Label("Bandeja vacía", systemImage: "tray")
                } description: {
                    Text("Agrega fotos o archivos y arrástralos a la derecha para enviarlos.")
                }
            } else {
                ScrollView {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 96), spacing: 12)], spacing: 12) {
                        ForEach(model.tray) { item in
                            TrayCell(item: item) {
                                if let peer = model.selectedPeer {
                                    Task { await model.send(item, to: peer) }
                                }
                            }
                            .onTapGesture {
                                if let peer = model.selectedPeer {
                                    Task { await model.send(item, to: peer) }
                                }
                            }
                        }
                    }
                    .padding()
                }
            }
        }
        .frame(maxWidth: .infinity)
    }

    private var devices: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Dispositivos").font(.headline)
            if model.peers.isEmpty {
                Text("Buscando…\nAbre Aire en tu PC Linux en la misma red Wi-Fi.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            ForEach(model.peers) { peer in
                Button {
                    model.selectedPeerID = peer.id
                } label: {
                    HStack {
                        Image(systemName: peer.isLinux ? "laptopcomputer" : "iphone")
                        VStack(alignment: .leading) {
                            Text(peer.name).lineLimit(1)
                            Text(peer.host).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(model.selectedPeer?.id == peer.id ? Color.accentColor.opacity(0.18) : Color.secondary.opacity(0.08),
                                in: RoundedRectangle(cornerRadius: 10))
                }
                .buttonStyle(.plain)
            }
            Spacer()
            Text("Toca un archivo o arrástralo → para enviarlo al dispositivo marcado.")
                .font(.caption).foregroundStyle(.secondary)
        }
        .padding(12)
    }

    private var logBar: some View {
        VStack(alignment: .leading, spacing: 2) {
            Divider()
            ForEach(model.log.prefix(3), id: \.self) { line in
                Text(line).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Miniatura arrastrable: al soltarla hacia la derecha "vuela" fuera y se envía.
private struct TrayCell: View {
    let item: TrayItem
    let onFling: () -> Void
    @GestureState private var drag: CGSize = .zero
    @State private var flying = false

    var body: some View {
        VStack(spacing: 4) {
            thumb
                .frame(width: 96, height: 96)
                .clipShape(RoundedRectangle(cornerRadius: 12))
                .overlay {
                    if flying || drag.width > 40 {
                        Image(systemName: "arrow.right.circle.fill")
                            .font(.title)
                            .foregroundStyle(.white)
                            .shadow(radius: 4)
                    }
                }
                .offset(x: flying ? 320 : drag.width, y: flying ? 0 : drag.height)
                .scaleEffect(flying ? 0.15 : 1)
                .opacity(flying ? 0 : 1)
                .gesture(
                    DragGesture(minimumDistance: 8)
                        .updating($drag) { value, state, _ in state = value.translation }
                        .onEnded { value in
                            if value.translation.width > 90 {
                                withAnimation(.easeIn(duration: 0.45)) { flying = true }
                                DispatchQueue.main.asyncAfter(deadline: .now() + 0.45) {
                                    onFling()
                                    flying = false
                                }
                            }
                        }
                )
            Text(item.name).font(.caption).lineLimit(1)
            Text(humanSize(item.size)).font(.caption2).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder private var thumb: some View {
        if item.isImage, let img = UIImage(contentsOfFile: item.url.path) {
            Image(uiImage: img).resizable().scaledToFill()
        } else {
            ZStack {
                Color.secondary.opacity(0.12)
                Image(systemName: "doc.fill").font(.largeTitle).foregroundStyle(.secondary)
            }
        }
    }
}
