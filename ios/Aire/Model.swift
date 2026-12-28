import Foundation
import Network
import Observation
import UIKit

let airePort = 53319
let aireServiceType = "_aire._tcp"

struct Peer: Identifiable, Hashable, Sendable {
    var id: String { "\(host):\(port)" }
    let name: String
    let host: String
    let port: Int
    var isLinux: Bool { platform == "linux" }
    var platform: String = "?"
}

struct FileMeta: Codable, Hashable, Sendable {
    let name: String
    let size: Int64
}

struct TrayItem: Identifiable, Hashable, Sendable {
    let id = UUID()
    let name: String
    let size: Int64
    let url: URL
    var isImage: Bool {
        ["jpg", "jpeg", "png", "gif", "heic", "webp", "avif"]
            .contains(url.pathExtension.lowercased())
    }
}

struct Offer: Identifiable, Sendable {
    let id = UUID()
    let from: String
    let files: [FileMeta]
    let continuation: CheckedContinuation<Bool, Never>
}

struct OfferBody: Codable {
    let from: String
    let files: [FileMeta]
}

struct OfferReply: Codable {
    let token: String
    let accepted: [String]
}

struct InfoReply: Codable {
    let name: String
    let platform: String
    let version: Int
    let port: Int
}

/// Descubrimiento Bonjour (_aire._tcp).
final class Browser: NSObject, NetServiceBrowserDelegate, NetServiceDelegate, @unchecked Sendable {
    var onChange: (@MainActor (Peer) -> Void)?
    var ownName: String = ""
    private let browser = NetServiceBrowser()
    private var services: [NetService] = []

    func start() {
        browser.delegate = self
        browser.searchForServices(ofType: aireServiceType, inDomain: "local.")
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        guard service.name != ownName else { return }
        service.delegate = self
        services.append(service)
        service.resolve(withTimeout: 5)
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {}

    func netServiceDidResolveAddress(_ service: NetService) {
        guard let host = service.hostName else { return }
        let peer = Peer(name: service.name, host: host, port: service.port > 0 ? service.port : airePort)
        Task { @MainActor in self.onChange?(peer) }
    }
}

private final class ConnBox: @unchecked Sendable {
    let lock = NSLock()
    var conns: [NWConnection] = []
    func add(_ c: NWConnection) { lock.lock(); conns.append(c); lock.unlock() }
}

@MainActor
@Observable
final class AireModel {
    var deviceName: String
    var peers: [Peer] = []
    var tray: [TrayItem] = []
    var selectedPeerID: String?
    var pendingOffer: Offer?
    var status = "Buscando dispositivos…"
    var log: [String] = []

    private let browser = Browser()
    private var listener: NWListener?
    private var service: NetService?
    private var acceptedTokens: [String: Set<String>] = [:]
    private let connBox = ConnBox()

    var selectedPeer: Peer? { peers.first { $0.id == selectedPeerID } ?? peers.first }

    init() {
        deviceName = UserDefaults.standard.string(forKey: "aire.name") ?? UIDevice.current.name
        browser.ownName = deviceName
        browser.onChange = { [weak self] peer in
            Task { @MainActor in self?.addPeer(peer) }
        }
    }

    func start() {
        startServer()
        browser.start()
        publish()
    }

    func saveName(_ name: String) {
        deviceName = name
        UserDefaults.standard.set(name, forKey: "aire.name")
        browser.ownName = name
        service?.stop()
        publish()
    }

    private func addPeer(_ peer: Peer) {
        if let i = peers.firstIndex(where: { $0.id == peer.id }) {
            peers[i] = peer
        } else {
            peers.append(peer)
            status = "\(peers.count) dispositivo(s) cerca"
            say("Veo a \(peer.name)")
        }
    }

    func say(_ text: String) {
        log.insert(text, at: 0)
        if log.count > 30 { log.removeLast(log.count - 30) }
    }

    // MARK: - Servidor (recibir)

    private func startServer() {
        do {
            listener = try NWListener(using: .tcp, on: NWEndpoint.Port(rawValue: UInt16(airePort))!)
        } catch {
            say("No pude abrir el puerto \(airePort): \(error.localizedDescription)")
            return
        }
        listener?.newConnectionHandler = { [weak self] conn in
            self?.connBox.add(conn)
            conn.start(queue: .global())
            Task { @MainActor in self?.receive(conn, into: Data()) }
        }
        listener?.start(queue: .global())
    }

    private func publish() {
        service?.stop()
        let s = NetService(domain: "local.", type: "\(aireServiceType).", name: deviceName, port: Int32(airePort))
        service = s
        s.publish()
    }

    private func receive(_ conn: NWConnection, into buffer: Data) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { [weak self] data, _, isComplete, error in
            guard let self, let data, !data.isEmpty || isComplete, error == nil else {
                conn.cancel(); return
            }
            var buf = buffer
            buf.append(data)
            if let response = self.readyResponse(buf) {
                conn.send(content: response, completion: .contentProcessed { _ in conn.cancel() })
            } else if isComplete {
                conn.cancel()
            } else {
                self.receive(conn, into: buf)
            }
        }
    }

    /// Devuelve la respuesta HTTP si el mensaje ya está completo.
    private func readyResponse(_ buf: Data) -> Data? {
        let sep = Data("\r\n\r\n".utf8)
        guard let r = buf.range(of: sep) else { return nil }
        let head = String(data: buf[..<r.lowerBound], encoding: .utf8) ?? ""
        let lines = head.components(separatedBy: "\r\n")
        guard let first = lines.first else { return nil }
        var contentLength = 0
        for line in lines where line.lowercased().hasPrefix("content-length:") {
            contentLength = Int(line.split(separator: ":").last ?? "0") ?? 0
        }
        let bodyStart = r.upperBound
        guard buf.count - bodyStart >= contentLength else { return nil }
        let body = Data(buf[bodyStart..<(bodyStart + contentLength)])
        return handle(firstLine: first, body: body)
    }

    private func handle(firstLine: String, body: Data) -> Data {
        let parts = firstLine.split(separator: " ")
        guard parts.count >= 2 else { return http(400, "bad request") }
        let method = String(parts[0])
        let path = String(parts[1])
        let base = path.split(separator: "?").first.map(String.init) ?? path
        let query = path.split(separator: "?").count > 1
            ? String(path.split(separator: "?")[1]) : ""
        var params: [String: String] = [:]
        for pair in query.split(separator: "&") {
            let kv = pair.split(separator: "=", maxSplits: 1)
            if kv.count == 2 {
                params[String(kv[0])] = String(kv[1]).removingPercentEncoding ?? String(kv[1])
            }
        }

        switch (method, base) {
        case ("GET", "/info"):
            return json(InfoReply(name: deviceName, platform: "ios", version: 1, port: airePort))
        case ("POST", "/offer"):
            guard let offer = try? JSONDecoder().decode(OfferBody.self, from: body) else {
                return http(400, "bad offer")
            }
            let accepted = awaitOffer(from: offer)
            if !accepted {
                return json(OfferReply(token: "", accepted: []), status: 403)
            }
            let token = UUID().uuidString
            acceptedTokens[token] = Set(offer.files.map(\.name))
            return json(OfferReply(token: token, accepted: offer.files.map(\.name)))
        case ("PUT", "/upload"):
            guard let token = params["token"], let name = params["name"],
                  acceptedTokens[token]?.contains(name) == true else {
                return http(403, "no token")
            }
            let url = receivedDir().appendingPathComponent(sanitized(name))
            try? body.write(to: unique(url))
            say("Recibí \(name)")
            return http(201, "ok")
        default:
            return http(404, "not found")
        }
    }

    /// Muestra la oferta en pantalla y espera la respuesta del usuario (máx. 90 s).
    private func awaitOffer(from offer: OfferBody) -> Bool {
        var result = false
        let sem = DispatchSemaphore(value: 0)
        Task { @MainActor in
            let ok = await withCheckedContinuation { (cont: CheckedContinuation<Bool, Never>) in
                pendingOffer = Offer(from: offer.from, files: offer.files, continuation: cont)
                Task {
                    try? await Task.sleep(nanoseconds: 90_000_000_000)
                    if let pending = pendingOffer, pending.from == offer.from {
                        pendingOffer = nil
                        cont.resume(returning: false)
                    }
                }
            }
            result = ok
            sem.signal()
        }
        sem.wait()
        return result
    }

    func answerOffer(_ accept: Bool) {
        pendingOffer?.continuation.resume(returning: accept)
        pendingOffer = nil
    }

    private func http(_ code: Int, _ text: String) -> Data {
        Data("HTTP/1.1 \(code) \(text)\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8)
    }

    private func json<T: Encodable>(_ value: T, status: Int = 200) -> Data {
        let body = (try? JSONEncoder().encode(value)) ?? Data()
        var head = "HTTP/1.1 \(status) OK\r\nContent-Type: application/json\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n"
        head += ""
        return Data(head.utf8) + body
    }

    // MARK: - Cliente (enviar)

    func send(_ item: TrayItem, to peer: Peer) async {
        guard let data = try? Data(contentsOf: item.url) else { return }
        do {
            let base = "http://\(peer.host):\(peer.port)"
            var req = URLRequest(url: URL(string: "\(base)/offer")!)
            req.httpMethod = "POST"
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = try JSONEncoder().encode(
                OfferBody(from: deviceName, files: [FileMeta(name: item.name, size: Int64(data.count))]))
            req.timeoutInterval = 120
            let (reply, resp) = try await URLSession.shared.data(for: req)
            guard let httpResp = resp as? HTTPURLResponse, httpResp.statusCode == 200,
                  let offer = try? JSONDecoder().decode(OfferReply.self, from: reply),
                  offer.accepted.contains(item.name) else {
                say("\(peer.name) rechazó \(item.name)")
                try? await Task.sleep(nanoseconds: 600_000_000)
                return
            }
            var up = URLRequest(url: URL(string: "\(base)/upload")!)
            up.httpMethod = "PUT"
            up.httpBody = data
            var comps = URLComponents(string: "\(base)/upload")!
            comps.queryItems = [
                URLQueryItem(name: "token", value: offer.token),
                URLQueryItem(name: "name", value: item.name),
            ]
            up.url = comps.url
            up.timeoutInterval = 600
            let (_, upResp) = try await URLSession.shared.data(for: up)
            if (upResp as? HTTPURLResponse)?.statusCode == 201 {
                say("Envié \(item.name) a \(peer.name)")
            } else {
                say("Falló la subida de \(item.name)")
            }
        } catch {
            say("Error con \(peer.name): \(error.localizedDescription)")
        }
    }

    // MARK: - Archivos

    func importFile(_ url: URL) {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let dir = trayDir()
        let dest = unique(dir.appendingPathComponent(url.lastPathComponent))
        try? FileManager.default.copyItem(at: url, to: dest)
        let size = (try? dest.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
        tray.append(TrayItem(name: dest.lastPathComponent, size: Int64(size), url: dest))
    }

    func importData(_ data: Data, suggestedName: String) {
        let dest = unique(trayDir().appendingPathComponent(suggestedName))
        try? data.write(to: dest)
        tray.append(TrayItem(name: dest.lastPathComponent, size: Int64(data.count), url: dest))
    }

    private func trayDir() -> URL { dir("Bandeja") }
    private func receivedDir() -> URL { dir("Aire") }

    private func dir(_ name: String) -> URL {
        let base = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let d = base.appendingPathComponent(name, isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d
    }

    private func unique(_ url: URL) -> URL {
        if !FileManager.default.fileExists(atPath: url.path) { return url }
        let stem = url.deletingPathExtension().lastPathComponent
        let ext = url.pathExtension
        for i in 1...999 {
            let candidate = url.deletingLastPathComponent()
                .appendingPathComponent(ext.isEmpty ? "\(stem) (\(i))" : "\(stem) (\(i)).\(ext)")
            if !FileManager.default.fileExists(atPath: candidate.path) { return candidate }
        }
        return url
    }

    private func sanitized(_ name: String) -> String {
        let clean = name.split(separator: "/").last.map(String.init) ?? name
        return clean.isEmpty ? "archivo" : clean
    }
}

func humanSize(_ size: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: size, countStyle: .file)
}
