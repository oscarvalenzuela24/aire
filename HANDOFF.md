# HANDOFF — Aire (AirDrop iPhone ↔ Linux, LocalSend bonito)

> Lee esto primero si eres otra IA o una persona que continúa el proyecto.
> Resumen: app iOS (SwiftUI nativa) + app Linux (Rust/GTK4) que se descubren
> por mDNS y se pasan archivos por HTTP en la LAN, con gesto de «arrastrar y
> volar» hacia el otro dispositivo. Repo pensado para compilar gratis en
> GitHub Actions (repo público): IPA sin firmar para AltStore/SideStore +
> binario Linux, igual que `uranio-nativo`, `peta` y `finance-ios`.

## De dónde viene la idea (captura de referencia)

La imagen del encargo es marketing de Apple del WWDC24: **iPhone Mirroring en
macOS Sequoia** (`Apple-WWDC24-macOS-Sequoia-iPhone-Mirroring-drag-and-drop`),
arrastrar fotos entre el iPhone y el Mac (llegó en Sequoia 15.1 / iOS 18.1).
No es AirDrop. Ese arrastre literal entre sistemas es imposible fuera del
ecosistema Apple (túnel privado de Continuity): un iOS no puede interceptar
un gesto hasta el borde ni soltar en el escritorio Linux. Por eso el gesto
se recrea **dentro de Aire**: en iPhone arrastras la miniatura a la derecha;
en Linux sueltas archivos de Nautilus sobre la ventana. No prometas más que eso.

## Estado verificado (2026-12-28)

- ✅ Linux compila y pasa tests en esta máquina:
  `cargo test --manifest-path linux/Cargo.toml` (2 tests en `protocol.rs`)
  y `cargo build --release` OK.
- ✅ Servidor Linux probado en loopback con curl:
  `GET /info` → JSON, `POST /offer` (modo `--servidor`, auto-acepta) → token,
  `PUT /upload?...` → HTTP 201 y el archivo aparece en `~/Downloads/Aire`.
- ⚠️ iOS **no compilado localmente** (máquina Linux). Se compila por primera
  vez en el job `ios` de GitHub Actions; es probable que el primer run dé
  errores de Swift a corregir ahí (ver «Sospechosos» abajo). Nadie ha probado
  aún iPhone real ↔ Linux en la misma Wi-Fi.

## Mapa del repo

```
aire/
├── HANDOFF.md              ← este archivo
├── README.md
├── .github/workflows/build.yml   ← Linux (test+release) e iOS (IPA sin firmar)
├── ios/
│   ├── project.yml         ← XcodeGen (bundle com.oscarvalenzuela24.aire, iOS 17+)
│   └── Aire/
│       ├── AireApp.swift
│       ├── Model.swift     ← descubrimiento Bonjour, servidor NWListener,
│       │                      cliente URLSession, bandeja, recepción (⇑ LO IMPORTANTE)
│       ├── ContentView.swift ← UI: bandeja arrastrable, dispositivos, sheet de oferta
│       └── Assets.xcassets/  ← iconos sin PNG todavía (warning en build, pendiente)
└── linux/
    ├── Cargo.toml          ← gtk4 0.11 (v4_12), mdns-sd 0.11, tiny_http, serde_json
    └── src/
        ├── main.rs         ← args --name "...", --servidor (headless, auto-acepta)
        ├── protocol.rs     ← puerto, sanitize(), percent-encode, tokens, tests
        ├── discovery.rs    ← anuncia/busca `_aire._tcp` con mdns-sd
        ├── server.rs       ← recibe /info /offer /upload (tiny_http, 1 hilo/petición)
        ├── client.rs       ← cliente HTTP mínimo std::net para enviar
        └── ui.rs           ← ventana GTK4: lista, zona de caída, animación, poller
```

## Protocolo Aire v1 (NO romper sin cambiar ambos lados)

- Descubrimiento: mDNS/Bonjour `_aire._tcp`, puerto fijo **53319**,
  TXT/propiedades: `name`, `platform` (`ios`|`linux`), `version=1`.
- Transporte: **HTTP plano en la LAN** (sin TLS en v1; ver pendientes).
  Mismo esquema de mensajes que LocalSend v2, pero puerto y rutas propias:
  - `GET /info` → `{"name","platform","version":1,"port":53319}`
  - `POST /offer` `{"from": nombre, "files":[{"name","size"}]}`
    → receptor pregunta al usuario (UI, máx. 90 s):
    - acepta: `200 {"token":"...","accepted":[nombres]}`
    - rechaza/tiempo: `403 {"token":"","accepted":[]}`
  - `PUT /upload?token=<t>&name=<percent-encoded>` cuerpo = bytes del archivo
    → `201`. El token solo vale para los nombres aceptados, una vez.
  - Los nombres Y LLEGADOS POR RED se pasan siempre por `sanitize()`
    (fuera rutas `/` y `\`, controles, `.` extremos; máx. 255).
- Recibidos: Linux → `~/Downloads/Aire/`; iOS → `Documents/Aire/`
  (visible en Archivos por `UIFileSharingEnabled`). Nombre repetido → ` (1)`, ` (2)`…
- iOS publica con `NetService` y descubre con `NetServiceBrowser`
  (resuelve `hostName`/`port`); Linux anuncia/busca con `mdns-sd`.
  Fallback manual por IP: solo Linux lo tiene (botón «Añadir por IP» + `/info`).

## Decisiones y límites conocidos (deudas v1)

1. **HTTP plano**: cualquiera en la Wi-Fi puede esnifar. Aceptable en v1
   porque el receptor confirma cada oferta, pero el paso natural es TLS
   autofirmado con fingerprint (como LocalSend) o compatibilidad LocalSend
   v2 en el puerto 53317 (descartada por ahora: es mucho protocolo).
2. **iOS guarda el cuerpo entero en memoria** al recibir (NWListener acumula
   `Data`) y al enviar (`Data(contentsOf:)` + `httpBody`). Vídeos grandes =
   riesgo de OOM. Pendiente: escritura incremental / `URLSession` por archivo.
3. **Envíos desde iPhone de uno en uno**: gesto → 1 archivo; toque → 1 archivo.
   La oferta soporta N archivos; falta selección múltiple en UI.
4. **La oferta en iOS usa un semáforo** sobre el hilo de red esperando al
   usuario (ver `awaitOffer` en `Model.swift`). Funciona pero es frágil;
   si molesta, migrar el servidor a `async` de verdad.
5. **Sin gesto global tipo Continuity** (imposible, ver arriba) y sin
   extensión de compartir desde Fotos todavía (es el paso 5 de abajo).
6. El servidor Linux en modo GUI pasa la oferta a la UI por un `mpsc` con
   poller GTK de 150 ms (`ui.rs`); en `--servidor` acepta todo siempre.
7. Nombres de dispositivo iguales en ambos lados se filtran como «yo mismo».

## Sospechosos en iOS para el primer run de CI (orden probable de errores)

1. `Offer` y `CheckedContinuation` cruzando actores en `awaitOffer`.
2. `ContentView`: `sheet(item:)` con `Binding<Offer?>` de solo lectura.
3. `Browser` (NSObject) + `@Observable` conviviendo; `hostName` de
   `NetService` puede venir sin resolver IP en algunos routers.
4. `TrayCell`: `UIImage(contentsOfFile:)` para HEIC; gestos y animación.
5. Iconos: `Assets.xcassets` sin ficheros PNG (debe ser solo warning).

## Cómo correr / compilar

```bash
# Linux
cd linux && cargo run                 # ventana GTK4
./target/release/aire --servidor      # solo receptor, auto-acepta
./target/release/aire --name "Mi PC"  # nombre anunciado (def.: Linux (<hostname>))

# iOS (desde el PC solo CI; en un Mac:)
cd ios && xcodegen generate && open Aire.xcodeproj
```

CI (`.github/workflows/build.yml`, patrón de `uranio-nativo`):
job Linux = `cargo test + build release` y artefacto `aire-linux`;
job iOS (`macos-26`) = XcodeGen + `xcodebuild CODE_SIGNING_ALLOWED=NO` +
IPA sin firmar como artefacto `Aire-ipa` (re-firmar con AltStore/SideStore;
con Apple Developer de pago, TestFlight normal).

Permisos iOS ya declarados en `ios/project.yml`: red local + `NSBonjourServices
[_aire._tcp]`, Fotos, compartir Archivos, ATS solo-red-local.

## Pendientes priorizados (siguiente sesión)

1. **Primer run de CI iOS**: corregir errores de compilación; subir el repo
   a GitHub público `oscarvalenzuela24/aire` si no existe todavía.
2. **Prueba real** iPhone ↔ Linux misma Wi-Fi: permiso de red local iOS,
   mDNS a través del router (muchos routers/AP aíslan clientes: si no se ven,
   el fallback por IP hay que portarlo también a iOS).
3. **Share Extension** en iOS («Compartir desde Fotos» → Aire → enviar) y
   selección múltiple; opcional: sustituir el gesto manual por
   `.draggable`/`.dropDestination` de SwiftUI.
4. **Streaming** en iOS (recibir sin acumular en RAM) y progreso por % real.
5. **TLS** autofirmado con fingerprint y aviso si cambia la huella del peer.
6. Icono de app (PNG 1024) y pulido de la animación de vuelo en ambos lados.
7. Test de integración Rust: levantar `server` en puerto efímero y enviar con
   `client` en loopback (hoy la prueba se hizo a mano con curl).

## Reglas para quien siga

- Responde en español, directo. Edita quirúrgicamente; no reformatees lo ajeno.
- Puerto 53319, servicio `_aire._tcp` y rutas `/info /offer /upload` son el
  contrato entre plataformas: si cambias uno, cambia `Model.swift` Y `protocol.rs`.
- Todo nombre de archivo que venga de red pasa por `sanitize()` antes de tocar disco.
- Antes de borrar archivos o reescribir historial git, pide confirmación.
