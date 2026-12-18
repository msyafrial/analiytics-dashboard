# Master Plan: Enterprise Multi-Gateway MQTT BLE Telemetry & Analytics Dashboard (100% Pure Laravel Rust + Native SSR)

> **Lokasi Proyek**: `D:\program\rust\laravel\analitics-dashbord`  
> **Stack**: **100% Pure Laravel Rust** (`laravel` crate di atas Tokio + Axum — **0% PHP**, tanpa PHP interpreter, tanpa Composer, tanpa XAMPP, tanpa jembatan IPC) + **Native Rust SSR (`MiniJinja`)** + **`idiomorph` (`~3 KB`)** + **TypeScript Ultra-Ringan (`< 18 KB` gzip)** + **Tailwind CSS v4**  
> **Transport**: Dual **HTTP / HTTPS (`WS` / `WSS`)** & Dual **MQTT / MQTTS (`1883` / `8883`)** berbasis `.env`  
> **Database**: `database-sqlite` (default lokal) & `database-postgres` (**100% Kompatibel PostgreSQL 15+**)  
> **Standar Kode**: **ISO/IEC 25010 Clean Architecture** (modular, mudah dianalisis pemula, minim komentar padat) + **100% Zero-Comment Web UI/UX**

---

## 1. Ringkasan Eksekutif & Arsitektur Native Rust SSR (`0% PHP`, `0 KB` Virtual DOM)

Proyek ini membangun platform **Multi-Gateway MQTT BLE Telemetry & Analytics Dashboard** kelas enterprise yang mengadopsi seluruh kapabilitas diagnostik halaman `test` pada gateway ESP32/nRF52840 (dekoder 13 protokol BLE, inspektor frame biner 44-byte, matriks paket tertolak 8 kategori, grafik performa 60 detik, grafik RSSI per-MAC 10s/60s, dan ekspor CSV/XLSX), lalu meningkatkannya menjadi **MQTT Client skala armada (multi-scanner)** berkecepatan ekstrem dalam **satu binary native Rust tunggal**.

### Pilar Utama Arsitektur

1. **100% Native Rust SSR (`MiniJinja` + `idiomorph` + High-DPI Canvas 2D)**:
   - Seluruh parsing, indexing, filtering, sorting, paginasi (`10` item), downsampling grafik, dan rendering HTML halaman maupun fragmen parsial dilakukan di Rust dalam **15–50 mikrodetik**.
   - Browser hanya memuat `idiomorph` (`~3 KB`) + modul TypeScript `< 18 KB` gzipped untuk menambal fragmen HTML SSR dari WebSocket (menjaga fokus input, posisi kursor, scroll, hover, dan drawer tetap utuh) serta menggambar dua grafik Canvas 2D (`requestAnimationFrame`), sehingga memori browser tetap konstan **$O(1)$ (`< 25 MB` RAM, 60 FPS)** pada beban **10.000–100.000+ pkt/s**.
   - Ikon menggunakan **Inline SVG Symbol Sprite** (`0 KB` JS bundle).
2. **Prefix-Driven Multi-Gateway Auto-Discovery (`<prefix>/data/+`)**:
   - Broker cukup dikonfigurasi berdasarkan **Topic Prefix** depan (`MQTT_TOPIC_PREFIXES=ar` atau multi-prefix `ar,sg`). Rust otomatis berlangganan `{p}/data/+`, `{p}/info/+/status`, `{p}/hb`, dan `{p}/res/+` untuk menemukan dan memproses seluruh scanner aktif secara paralel tanpa input `device_id` manual.
3. **Atribusi Fisika BLE Multi-Scanner (Anti-Sawtooth RSSI)**:
   - Setiap entri `UniqueBeacon` melacak struktur `by_gateway` per scanner, menentukan `strongest_gateway_id` dan `best_active_rssi` secara dinamis, serta memplot kurva terpisah per scanner agar grafik bebas artefak *sawtooth*.
4. **Dual Transport Penuh dari `.env` (`HTTP/HTTPS` & `MQTT/MQTTS`)**:
   - Web server mendukung **HTTP** maupun **HTTPS native (`rustls`)** serta *reverse-proxy TLS termination*, lengkap dengan peningkatan otomatis `ws://` $\leftrightarrow$ `wss://` dan `Secure` cookie.
   - MQTT client mendukung **MQTT (`1883`)** maupun **MQTTS (`8883` TLS 1.2/1.3 + CA/mTLS)** yang langsung dibootstrap dari `.env`.

### Kebutuhan Toolchain Lokal

- **Rust `1.99+` stable** (`rustup update stable`, dikunci via `rust-toolchain.toml` — peningkatan dari `1.87.0` saat ini).
- **Unified Laravel CLI** (`irm https://laravel.com/install.ps1 | iex`) dengan perintah `laravel new . --rust`, `laravel dev`, dan `laravel migrate` (atau `cargo run -- migrate`).
- **Node.js 24+ & Vite** khusus *build* CSS (`Tailwind CSS v4`) dan TypeScript (`< 18 KB` gzip) dengan `legalComments: 'none'` (tanpa Node runtime di produksi).

### Struktur Direktori Monorepo (`D:\program\rust\laravel\analitics-dashbord`)

```text
D:\program\rust\laravel\analitics-dashbord\
├── .env                          # Konfigurasi lengkap aktif (HTTP/HTTPS, MQTT/MQTTS, DB, Pipeline)
├── .env.example                  # Blueprint lengkap seluruh variable environment terstandar
├── rust-toolchain.toml           # Pin toolchain Rust >= 1.99
├── Cargo.toml                    # Crate `laravel` + rumqttc/rustls/axum-server/flume/ahash/compact_str/dashmap/rust_xlsxwriter
├── package.json                  # Vite, Tailwind CSS v4, TypeScript, idiomorph
├── vite.config.ts                # Konfigurasi build bersih (esbuild.legalComments = "none")
├── database/
│   ├── migrations/               # Migrasi schema Rust (100% portabel SQLite & PostgreSQL 15+)
│   └── seeders/                  # Seeder akun Admin/Engineer awal & preset default
├── resources/                    # ATURAN MUTLAK: 100% ZERO-COMMENT di seluruh views, css, dan ts
│   ├── css/                      # app.css + token semantik oklch (sinkron dengan design-system.md)
│   ├── views/                    # Template MiniJinja SSR murni (tanpa komentar HTML/Jinja)
│   │   ├── layouts/app.html
│   │   ├── dashboard/index.html
│   │   ├── brokers/index.html
│   │   ├── audit/index.html
│   │   ├── auth/login.html
│   │   └── partials/
│   │       ├── icon_sprite.html
│   │       ├── command_bar.html
│   │       ├── kpi_grid.html
│   │       ├── fifo_rows.html
│   │       ├── unique_cards.html
│   │       ├── raw44_drawer.html
│   │       ├── dropped_panel.html
│   │       ├── gateways_matrix.html
│   │       └── mac_options.html
│   └── ts/                       # Controller TypeScript ultra-ringan (< 18 KB gzip, zero comment)
│       ├── app.ts
│       ├── ws_viewport.ts
│       ├── canvas_perf.ts
│       ├── canvas_rssi.ts
│       ├── combobox.ts
│       └── command_palette.ts
├── src/
│   ├── main.rs                   # Entry point binary: boot AppConfig (.env), 4-stage pipeline, HTTP/HTTPS server
│   ├── config.rs                 # Typed AppConfig loader & fail-fast validator dari .env
│   ├── app.rs                    # State Arc<TelemetryState>, sharded channels, MiniJinja registry & scheduler
│   ├── lib.rs
│   ├── models/                   # user.rs, mqtt_broker.rs, gateway.rs, filter_preset.rs, audit_log.rs
│   ├── http/
│   │   ├── middleware/           # rbac.rs, security_headers.rs, rate_limit.rs, https_redirect.rs
│   │   └── handlers/             # dashboard.rs, brokers.rs, gateways.rs, filters.rs, exports.rs, auth.rs
│   ├── routes/
│   │   ├── web.rs                # Rute MiniJinja SSR pages & chunked streaming export
│   │   ├── api.rs                # Mutasi broker, alias gateway, filter preset, & perintah gateway
│   │   └── channels.rs           # Reverb/WS endpoint + ViewportSubscription handler + Origin guard
│   ├── telemetry/
│   │   ├── supervisor.rs         # Hot-swap broker aktif & multi-prefix subscription via tokio::sync::mpsc
│   │   ├── mqtt_client.rs        # Stage 1: Zero-Copy Socket Drain (rumqttc -> bytes::Bytes -> flume MPMC)
│   │   ├── workers.rs            # Stage 2: Sharded Multi-Core Decoder & Filter Workers (AtomicU64 counters)
│   │   ├── gateway_fleet.rs      # Auto-discovery scanner, per-gateway token bucket & heartbeat watchdog
│   │   ├── frame44.rs            # Stack-allocated 44B Slicer (#![forbid(unsafe_code)], zero unwrap/panic)
│   │   ├── ble_decoder.rs        # 13 protokol BLE (CompactString / fixed stack buffers) + ASCII & URL sanitizer
│   │   ├── filter_engine.rs      # Evaluasi 8 kategori filter klien & atomic reject counters
│   │   ├── registry.rs           # Stage 3: 64-Shard DashMap Unique Devices (cap 5.000 Tiered-LRU) + by_gateway
│   │   ├── ring_buffer.rs        # O(1) CircularRingBuffer (Tail FIFO 30 item, Pre-Downsampled RSSI 10s/60s)
│   │   ├── aggregator.rs         # Dual 1 Hz & 4 Hz Server Pre-Downsampler (Fleet & Per-Gateway)
│   │   ├── ssr_renderer.rs       # Stage 4: Per-Client ViewportSubscription MiniJinja Renderer + ahash diff
│   │   └── broadcaster.rs        # Backpressure-aware WS/WSS pusher (bounded 2-slot latest-wins, 100-500ms)
│   ├── security/
│   │   ├── ssrf.rs               # DNS resolver + CIDR blocklist validator sebelum TCP connect
│   │   ├── topic_guard.rs        # Regex whitelist prefix & exact segment demuxer (prefix, channel, gateway_id)
│   │   ├── crypto_box.rs         # Enkripsi AES-256-GCM DB fields + SecretString + Zeroize
│   │   ├── cmd_signer.rs         # Generator hash SHA-256(admin_user:admin_pass:cmd:seq)
│   │   └── csv_sanitizer.rs      # Formula-injection neutralization untuk CSV & XLSX
│   ├── export/
│   │   ├── csv_exporter.rs       # Zero-heap chunked streaming CSV (menyertakan gateway_id & topic_prefix)
│   │   └── xlsx_exporter.rs      # Streaming native XLSX (rust_xlsxwriter) untuk sesi & multi-scanner RSSI
│   └── bin/
│       └── ble_simulator.rs      # CLI dev-only: simulasi 4..8 gateway virtual hingga 20.000+ pkt/s stress test
├── storage/                      # File SQLite lokal, sertifikat TLS dev, & log runtime
├── tests/                        # Unit, fuzz/bounds, PostgreSQL, stress, & ui_cleanliness_test.rs
├── design-system.md              # Kontrak desain UI/UX tunggal (wajib diperbarui tiap ubahan UI/CSS)
└── PLAN.md                       # Dokumen rencana induk ini
```

---

## 2. Diagram Flowchart Arsitektur Extreme-Throughput SSR, Dual Transport & Keamanan

### A. Flowchart 4-Stage Pipeline, Dual Transport (`HTTP/HTTPS` & `MQTT/MQTTS`) & $O(1)$ Client Load

```mermaid
flowchart LR
    Env[".env + AppConfig Validator"] --> WebTls["HTTP / HTTPS (rustls) + WS / WSS"]
    Env --> MqttCfg["MQTT (1883) / MQTTS (8883)"]

    subgraph Edge["Multi-Gateway BLE Fleet (10k-100k+ pkt/s)"]
        GW1["Gateway A (ar/data/gw-01)"]
        GW2["Gateway B (ar/data/gw-02)"]
        GWN["Gateway N (sg/data/gw-0n)"]
    end

    subgraph Broker["MQTT / MQTTS Broker"]
        TData["Wildcard: prefix/data/+ (Binary Nx44B)"]
        TInfo["Wildcard: prefix/info/+/status"]
        THb["Channel: prefix/hb"]
        TCmd["Target: prefix/cmd/gateway_id"]
        TRes["Wildcard: prefix/res/+"]
    end

    subgraph SingleBinary["Single Native Binary: Laravel Rust (4-Stage Async Pipeline)"]
        S1["Stage 1: Zero-Copy Socket Drain (rumqttc -> bytes::Bytes)"]
        S2["Stage 2: Sharded Multi-Core BLE Workers (Stack 44B + AtomicU64)"]
        S3["Stage 3: 64-Shard DashMap (by_gateway) & Pre-Downsampler"]
        S4["Stage 4: MiniJinja SSR Viewport Projector + ahash Diff + Adaptive WS/WSS"]
        WebCtrl["Web Control: Auth, RBAC, Models, Chunked CSV/XLSX"]
    end

    DB[("SQLite / PostgreSQL 15+")]

    subgraph Browser["Clean Zero-Comment Browser (< 18 KB TS, < 25 MB RAM, 60 FPS)"]
        InitSSR["Initial Page Load: Full MiniJinja SSR HTML (0ms Blank)"]
        Morph["idiomorph DOM Patcher (Only Visible 10 Rows/Cards)"]
        Canvas["rAF High-DPI Canvas 2D (Pre-Downsampled 40/60 Points)"]
    end

    MqttCfg --> S1
    WebTls --> WebCtrl
    WebTls --> S4

    GW1 & GW2 & GWN -->|"Binary Frames"| TData
    GW1 & GW2 & GWN -->|"Birth/LWT & HB"| TInfo & THb
    TCmd -->|"Signed Cmd"| GW1 & GW2 & GWN
    GW1 & GW2 & GWN -->|"Ack"| TRes

    TData & TInfo & THb & TRes --> S1
    S1 -->|"QoS 1 Cmd"| TCmd
    S1 -->|"Lock-Free MPMC Bytes"| S2
    S2 -->|"Shard Update"| S3
    S2 -->|"Async Upsert"| WebCtrl
    S3 -->|"Latest Snapshot"| S4
    S3 -->|"Streaming Read"| WebCtrl
    WebCtrl <--> DB

    WebCtrl -->|"Full SSR HTML (HTTP/HTTPS)"| InitSSR
    S4 -->|"ahash Delta SSR HTML (WS/WSS)"| Morph
    S4 -->|"Numeric Points (40/60)"| Canvas
    Morph -->|"Viewport Intent (Tab, Page, Search, Scope)"| S4
```

### B. Flowchart Isolasi Armada, Per-Client `ViewportSubscription` & Adaptive Backpressure

```mermaid
flowchart TD
    PktIn(["Stage 1: Paket MQTT Masuk sebagai bytes::Bytes"]) --> TopicCheck{"Topic Guard (Prefix Whitelist & Valid Segmen)?"}
    TopicCheck -->|"Tidak"| DropAnom["Buang Paket & Atomic Counter Anomaly"]
    TopicCheck -->|"Ya"| ShardRoute["Hash (prefix, gateway_id) -> Pilih Worker Shard 0..W"]

    ShardRoute --> AutoDisc{"Gateway Terdaftar?"}
    AutoDisc -->|"Baru"| RegGw["Auto-Register Fleet (Cap 256) + Async Upsert DB"]
    AutoDisc -->|"Ada"| ChannelType{"Jenis Channel?"}
    RegGw --> ChannelType

    ChannelType -->|"info / hb / res"| CtrlUpdate["Update Status Birth/LWT, Watchdog HB, atau Command Ack"]
    ChannelType -->|"data"| RateCheck{"Token-Bucket Per-Gateway Lolos?"}

    RateCheck -->|"Burst Berlebih"| AtomicDropRate["Increment Atomic Drop Counter (Buffer/Rate)"]
    RateCheck -->|"Lolos"| Slice44["chunks_exact(44) Zero-Alloc Stack Parser + Sanitasi ASCII/URL"]

    Slice44 --> FilterEval{"Evaluasi Filter 8 Kategori"}
    FilterEval -->|"Gagal"| UpdateDrop["Increment Atomic Drop Matrix + Tail Dropped Buffer (10 item)"]
    FilterEval -->|"Lolos"| UpdateState["Increment AtomicU64, Update DashMap (Cap 5.000 Tiered-LRU), Tail FIFO (30 item) & 1Hz/4Hz Buckets"]

    CtrlUpdate & AtomicDropRate & UpdateDrop & UpdateState --> TickLoop(["Ticker Render Per-Client (100ms-500ms Adaptive)"])

    TickLoop --> ReadIntent["Baca ViewportSubscription Klien (scope, tab, query, page, expanded_macs, rssi_mac)"]
    ReadIntent --> RenderPartial["Render MiniJinja Hanya Komponen Terlihat (Max 10 Item) + Chart Array"]
    RenderPartial --> HashCheck{"ahash Fragmen Berubah dari Frame Sebelumnya?"}

    HashCheck -->|"Sama (Unchanged)"| SkipSend["Kirim 0 Bytes untuk Fragmen Ini"]
    HashCheck -->|"Berubah"| SendSlot{"Slot Bounded 2-Frame Penuh (Klien Lambat)?"}

    SendSlot -->|"Penuh"| CoalesceDrop["Timpa Frame Lama (Latest-State-Wins) & Naikkan Interval Pacing"]
    SendSlot -->|"Kosong"| PushWs(["Push Delta SSR HTML + Chart Ticks ke Browser idiomorph & Canvas"])
```

### C. Flowchart Eksekusi Perintah Jarak Jauh Per-Gateway (`ping`, `identify`, `reboot`)

```mermaid
flowchart TD
    Req(["Operator Pilih Scanner di Fleet & Klik Aksi (ping / identify / reboot)"]) --> AuthCheck{"Extractor Authenticated User Valid?"}
    AuthCheck -->|"Tidak"| Unauth(["HTTP 401 Unauthorized"])
    AuthCheck -->|"Ya"| RbacCheck{"Perintah = reboot & Role != Admin?"}

    RbacCheck -->|"Ya"| Forbid(["HTTP 403 Forbidden + Audit Denied"])
    RbacCheck -->|"Tidak"| RateCheck{"Lolos Per-User & Per-Gateway Rate Limit?"}

    RateCheck -->|"Tidak"| TooMany(["HTTP 429 Too Many Requests"])
    RateCheck -->|"Ya"| LookupGw["Ambil topic_prefix & device_id Tervalidasi dari DB gateways"]

    LookupGw --> AtomicSeq["DB Transaction: Atomic Increment gateways.last_cmd_seq (i64 / BIGINT)"]
    AtomicSeq --> DecryptSecret["Dekripsi gateway_admin_user & gateway_admin_pass (AES-256-GCM ke SecretString)"]
    DecryptSecret --> ComputeHash["Hitung SHA-256(admin_user:admin_pass:cmd:seq) + Zeroize Secret Langsung"]
    ComputeHash --> MpscSend["Kirim Target (prefix, device_id, payload) via mpsc ke mqtt_client"]
    MpscSend --> PubCmd["Publish QoS 1 ke prefix/cmd/device_id"]
    PubCmd --> WaitRes{"Respon Masuk di prefix/res/device_id (timeout 5s)?"}

    WaitRes -->|"Timeout"| LogTimeout["Simpan audit_logs (status=timeout) & Push Toast SSR"]
    WaitRes -->|"Cocok seq"| LogOk["Simpan audit_logs (status=ok/err, code) & Push Toast SSR"]
```

---

## 3. Arsitektur Performa Ekstrem ("O(1) Client Burden" pada 10.000–100.000+ pkt/s)

| Pilar Rekayasa | Mekanisme Teknis | Dampak Terukur |
| :--- | :--- | :--- |
| **1. Zero-Copy Socket Drain (`bytes::Bytes`)** | `rumqttc` EventLoop memindahkan `Bytes` (*reference-counted*) ke antrean MPMC *lock-free* (`flume`) tanpa parsing di thread socket. | Nol kemacetan socket MQTT pada burst ekstrem. |
| **2. Sharded Multi-Core Workers & Stack Parsing** | Worker paralel (di-shard berdasarkan hash `(prefix, gateway_id)`) memproses `chunks_exact(44)` menggunakan struct *stack-allocated* (`CompactString`, fixed arrays). | Skalabilitas linear multi-core tanpa *heap allocation churn*. |
| **3. Lock-Free `AtomicU64` + O(1) Tail-Sampling** | 100% paket memperbarui `AtomicU64` & *bucket* grafik 1Hz/4Hz, sementara pratinjau `FIFO Stream` hanya menjaga **30 item ekor terbaru** dan `Dropped Data` **10 item**. | Nol CPU terbuang memformat baris di luar viewport. |
| **4. Server-Driven `ViewportSubscription` (MiniJinja SSR)** | Pencarian, filter, sorting, paginasi (`10` item), dan rendering 13 protokol BLE berjalan **100% di Rust**. | Browser hanya menerima HTML untuk **maksimal 10 item** yang tampil. |
| **5. `ahash` Delta Diffing & On-Demand Drawer SSR** | Fragmen SSR yang hash `ahash`-nya sama tidak dikirim (`0 byte`); bedah hex `Raw 44B` hanya di-render saat diklik. | Hemat 60–90% bandwidth WebSocket. |
| **6. Backpressure-Aware Adaptive Pacing (`150–500ms`)** | Slot `latest-state-wins` berkapasitas 2 frame per socket; klien cepat mendapat **5–10 Hz**, klien lambat otomatis turun ke **2–4 Hz**. | Nol *bufferbloat* dan UI selalu **60 FPS**. |
| **7. Server-Streamed Exports (`Transfer-Encoding: chunked`)** | `.csv` dan `.xlsx` di-stream langsung dari Rust tanpa buffer JS. | `0 MB` beban RAM client saat ekspor dataset besar. |

### Matriks Jaminan Skalabilitas Client (`O(1)` Invariant)

| Beban Masuk MQTT | CPU & Memori Rust Workers | Bandwidth WebSocket ke Browser | Jumlah Node DOM Tabel/Kartu | RAM Tab Browser | Frame Rate UI & Canvas |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **100 pkt/s** | `< 1% CPU`, `~18 MB` RAM | `~4–12 KB/s` | Tetap `10` item/halaman | `< 25 MB` | **60 FPS** |
| **5.000 pkt/s** | `~4–8% CPU`, `~35 MB` RAM | `~8–22 KB/s` (delta SSR) | Tetap `10` item/halaman | `< 25 MB` | **60 FPS** |
| **100.000+ pkt/s** | Multi-core linear scaling, `~65 MB` RAM (*bounded*) | `~12–28 KB/s` (terkoalesensi + `ahash`) | Tetap `10` item/halaman | `< 25 MB` | **60 FPS** |

---

## 4. Spesifikasi Protokol MQTT Multi-Gateway & Dekoder 13 Protokol BLE

### A. Matriks Subscription Prefix & Topik MQTT

| Channel | Pola Subscription | QoS | Retain | Format Payload | Peran Multi-Gateway |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Telemetry** | `<prefix>/data/+` | `0 / 1` | Tidak | Biner $N \times 44$ byte | Ekstrak `gateway_id` dari segmen ke-3; auto-discovery scanner & stream frame |
| **Gateway Status** | `<prefix>/info/+/status` | `1` | Ya | JSON (`status`, `device_id`, `model`, `mode`, `ipwlan`, `ipeth`, `firm_ver`, `ui_ver`, `dev_ver`) | Auto-discovery status Birth (`online`), LWT (`offline`), dan `restart` tiap unit |
| **Heartbeat** | `<prefix>/hb` | `0` | Tidak | String plaintext `device_id` (default tiap 5 detik) | Watchdog per-scanner; menandai `stale` bila absen $> 3\times$ interval |
| **Remote Command** | `<prefix>/cmd/<device_id>` *(Publish)* | `1` | Tidak | JSON `{"cmd":"ping\|identify\|reboot","seq":<u32>,"auth":"<64-hex-sha256>"}` | Kendali jarak jauh spesifik ke unit scanner terpilih |
| **Command Response** | `<prefix>/res/+` | `1` | Tidak | JSON `{"res":"ok\|err","code":0..4,"cmd":"...","seq":<u32>}` | Korelasi hasil perintah tiap scanner berdasarkan segmen topik + `seq` |

### B. Struktur Frame Biner 44-Byte (`MqttBleFrame44`)

| Offset | Ukuran | Field | Tipe Data | Keterangan |
| :--- | :--- | :--- | :--- | :--- |
| `0..3` | 4 Byte | `timestamp` | `u32` Big-Endian | Unix Epoch detik |
| `4..9` | 6 Byte | `mac` | `[u8; 6]` | Alamat MAC BLE Big-Endian (`AA:BB:CC:DD:EE:FF`) |
| `10` | 1 Byte | `pdu_type` | `u8` | `0: ADV_IND`, `1: ADV_DIRECT_IND`, `2: ADV_NONCONN_IND`, `3: SCAN_REQ`, `4: SCAN_RSP`, `5: CONNECT_IND`, `6: ADV_SCAN_IND` |
| `11` | 1 Byte | `rssi` | `i8` | Kekuatan sinyal dBm (`-128` s.d. `+127`) |
| `12` | 1 Byte | `payload_len` | `u8` | Panjang efektif AD (`0..31`; nilai `> 31` ditandai *malformed*) |
| `13..43` | 31 Byte | `ad_payload` | `[u8; 31]` | Struktur AD mentah (zero-padded) |

### C. Dekoder 13 Protokol BLE (Porting Identik ke Rust)

1. `ibeacon` (`AD 0xFF`, `4C 00 02 15`): `uuid`, `major`, `minor`, `ranging`.
2. `minew_ext` (`AD 0x16`, `FFE1`, panjang $\ge 22$B): `uuid`, `major`, `minor`, `battery`, `ranging`.
3. `minew_info` (`AD 0x08` / `0x09`): `name`.
4. `eddy_uid` (`AD 0x16`, `AA FE 00`): `type`, `namespace`, `instance`, `ranging`.
5. `eddy_url` (`AD 0x16`, `AA FE 10`): `type`, `url` (sanitasi skema `http`/`https`), `ranging`.
6. `eddy_tlm` (`AD 0x16`, `AA FE 20`): `type`, `battery`, `temp`, `advCount`, `uptime`.
7. `moko_alarm` (`AD 0x16`, `E0 FE`, `0x20..0x23`): `mode`, `status`, `count`, `deviceId`, `firmware`, `password`, `name`.
8. `moko_sensor` (`AD 0x16`, `00 EA`): `battery`, `temp`, `accel`, `scale`, `threshold`, `ranging`, `mac`, `txPower`.
9. `moko_device` (`AD 0x16`, `AB FE 40`): `battery`, `firmware`, `lightSensor`, `light`, `connectable`, `interval`, `ranging`, `mac`, `txPower`, `name`.
10. `moko_ibeacon` (`AD 0x16`, `AB FE 50`): `interval`, `major`, `minor`, `uuid`, `ranging`, `txPower`.
11. `moko_acc` (`AD 0x16`, `AB FE 60`): `accel`, `scale`, `rate`, `threshold`, `battery`, `interval`, `ranging`, `mac`, `txPower`.
12. `moko_th` (`AD 0x16`, `AB FE 70`): `temp`, `humidity`, `battery`, `interval`, `ranging`, `mac`, `txPower`.
13. `raw` (Fallback BLE AD): `advType`, `length`, `adType`.

---

## 5. Arsitektur Keamanan Menyeluruh (HTTP/HTTPS, MQTT/MQTTS, SSR Auto-Escape & Anti-DoS)

| Permukaan Serangan | Risiko Spesifik | Kontrol Mitigasi Wajib |
| :--- | :--- | :--- |
| **1. Transport Web HTTP/HTTPS & MQTT/MQTTS** | *Sniffing* kredensial web/MQTT, downgrade attack, sertifikat palsu MITM. | • Web mendukung **HTTPS native (`rustls`)** via `SERVER_TLS_ENABLED=true` maupun *reverse-proxy TLS* (`TRUSTED_PROXIES`, `FORCE_HTTPS=true`, header HSTS).<br>• Cookie sesi otomatis mengaktifkan flag `Secure` pada HTTPS dan WS otomatis beralih ke `wss://`.<br>• MQTT mendukung `mqtt://` (1883) & `mqtts://` (8883 TLS 1.2/1.3 `rustls` + `webpki-roots` + Custom CA PEM + mTLS Client Cert/Key).<br>• Kredensial broker & password admin gateway dienkripsi di DB (`AES-256-GCM`) dan dipegang Rust dengan `SecretString` + `Zeroize`. Browser tidak pernah menerima kredensial MQTT. |
| **2. SSRF & DNS Rebinding via Form Broker** | Penyerang mengarahkan koneksi MQTT ke layanan internal (`169.254.169.254`, `127.0.0.1:6379`). | • Validasi DNS + CIDR blocklist di `src/security/ssrf.rs` tepat sebelum TCP connect (`169.254.0.0/16`, `0.0.0.0/8`, `100.64.0.0/10`, multicast, `fe80::/10`, loopback diblokir kecuali `MQTT_ALLOW_LOCALHOST=true` dengan port `[1883, 8883]`).<br>• Socket disambungkan ke `SocketAddr` terverifikasi dengan *TLS SNI hostname pinning*. |
| **3. Topic Wildcard Injection & Rogue Scanner Flooding** | Injeksi `#`, `+`, `/`, `$SYS` atau satu scanner membanjiri `{prefix}/data/+`. | • Whitelist regex `^[a-z0-9_-]{1,24}$` untuk prefix & `^[a-z0-9_-]{1,32}$` untuk `gateway_id`.<br>• Batas `MAX_GATEWAYS = 256` + *token-bucket rate limiter* independen per `gateway_id`. |
| **4. Malformed Binary Payload & Memory Exhaustion** | Panjang `ad_len > 31`, paket MQTT raksasa, atau *Random-MAC flood*. | • `#![forbid(unsafe_code)]`, nol `unwrap()`/`expect()`/`indexing_slicing` di parser, `set_max_packet_size(16_384, 16_384)`, `checked_add`, sanitasi ASCII & URL scheme (`http`/`https`), serta `MAX_UNIQUE_DEVICES = 5_000` (Tiered-LRU). |
| **5. XSS pada Fragmen SSR & Pembajakan WS/WSS (CSWSH)** | Injeksi HTML/JS lewat nama beacon atau koneksi WS lintas situs. | • `MiniJinja` **AutoEscape HTML** aktif di seluruh template (larangan keras `|safe` pada data BLE).<br>• Upgrade WS/WSS wajib `Authenticated<User>` via session cookie + validasi ketat header `Origin` terhadap `APP_URL`. |
| **6. Command Replay & Privilege Escalation** | Eksekusi `reboot` oleh `Engineer`, atau replay `seq` pada `{prefix}/cmd/{device_id}`. | • RBAC `Role::Admin` untuk `reboot`, broker, & alias gateway; atomic increment `last_cmd_seq` (`i64`) per-gateway; `SHA-256(admin_user:admin_pass:cmd:seq)` + `Zeroize`; `audit_logs`. |
| **7. Ekspor CSV/XLSX & Web Hardening** | *Formula Injection* (`=CMD|...`) di Excel, CSRF, session hijacking. | • Prefix `'` otomatis untuk sel yang diawali `=`, `+`, `-`, `@`, `\t`, `\r`; password `Argon2id`; CSRF token; CSP ketat; `X-Content-Type-Options: nosniff`; `X-Frame-Options: DENY`. |

---

## 6. Skema Database Typed Rust (`database-sqlite` & `database-postgres`)

1. **Zero Dialect-Specific Raw SQL**: 100% schema builder & query builder portabel (`laravel` Rust crate).
2. **Strict Boolean Bindings**: Tipe native boolean & parameter `bool` (`true`/`false`).
3. **JSONB Native Support**: `topic_prefixes`, `rules`, `metadata` bertipe `JSONB` di PostgreSQL & `TEXT` JSON di SQLite.
4. **BIGINT (`i64`) untuk Unsigned 32-bit**: Seluruh counter, epoch, dan `last_cmd_seq` memakai `i64` (`INT8`) agar aman dari *overflow* PostgreSQL `INT4`.
5. **Normalisasi Case Kanonik**: `lowercase` untuk `device_id`/`topic_prefix`, `UPPERCASE` untuk `mac_address`.
6. **String-Backed Rust Enums**: Kolom `varchar(32)` + Rust `enum` (menghindari tipe `ENUM` PostgreSQL).
7. **Kolom `TEXT` untuk Ciphertext**: Seluruh secret terenkripsi AES-256-GCM memakai `TEXT`.

| Nama Tabel | Kolom Kunci & Tipe | Catatan Multi-Gateway & Keamanan |
| :--- | :--- | :--- |
| **`users`** | `id`, `name`, `email` (unique), `password`, `role` (`string(20)`), `remember_token`, `timestamps` | Hashing `Argon2id`, RBAC `admin` \| `engineer` |
| **`mqtt_brokers`** | `id`, `name`, `scheme` (`mqtt` \| `mqtts`), `host`, `port`, `topic_prefixes` (`jsonb`), `username`, `password` (`text` enc), `tls_verify` (`bool`), `ca_cert_pem` (`text` enc), `client_cert_pem` (`text` enc), `client_key_pem` (`text` enc), `keepalive_sec`, `is_active` (`bool`), `last_connected_at`, `timestamps` | Mendukung multi-prefix (`["ar", "sg"]`); disinkronkan dari `.env` saat boot |
| **`gateways`** | `id`, `mqtt_broker_id` (FK), `topic_prefix`, `device_id`, `alias`, `zone`, `model`, `uplink_mode`, `ip_wlan`, `ip_eth`, `firm_ver`, `ui_ver`, `dev_ver`, `status`, `last_heartbeat_at`, `gateway_admin_user` (`enc`), `gateway_admin_pass` (`text` enc), `last_cmd_seq` (`bigInteger`), `timestamps` | Unique composite `(mqtt_broker_id, topic_prefix, device_id)`; auto-upsert saat *auto-discovery* |
| **`filter_presets`** | `id`, `name`, `scope_gateway_id`, `rules` (`jsonb`), `is_default` (`bool`), `created_by` (FK), `timestamps` | `rssi_min`, `uuid`, `majors[]`, `reject_unknown`, `max_drift_sec` |
| **`audit_logs`** | `id`, `user_id` (FK), `action`, `target_type`, `target_id`, `metadata` (`jsonb`), `ip_address`, `user_agent`, `created_at` | Append-only audit log |

---

## 7. Desain UI/UX Kelas Enterprise Multi-Gateway, `design-system.md` & Modul Layar

Antarmuka dirancang setara **Linear**, **Datadog**, **Cloudflare Radar**, dan **Cisco Meraki** dengan rendering awal `MiniJinja` SSR dan *morph* `idiomorph` + Canvas 2D `rAF`:

1. **Continuous Always-On UX (Tanpa Tombol Start/Stop)**: Pembacaan berjalan otomatis selama halaman terbuka.
2. **Operational Command Bar (`56px`)**: *Broker Status Pill* (`MQTTS · host:port · ar/+`), *Fleet Scope Switcher* (`All Gateways` atau scanner spesifik), *Command Palette* (`Ctrl+K`), tombol `Filter`, `Reset View`, dan `Export CSV`.
3. **Sistem Warna Semantik (`oklch` Tokens)**:
   - **Dark Mode (Default)**: Kanvas `#090B10`, Surface-1 `#0F1219`, Surface-2 `#151A24`, Elevated `#1C2230`, hairline `oklch(1 0 0 / 0.07)`.
   - **Light Mode**: Kanvas `#F8FAFC`, Surface-1 `#FFFFFF`, Surface-2 `#F1F5F9`, teks utama `#0F172A` (kontras $\ge 4.5:1$ WCAG AA), *transition suppression* 1 frame saat toggle tema.
   - Satu aksen utama (`#0EA5E9`), kartu KPI permukaan netral seragam, *micro-dot* protokol `6px`, dan hingga 4 warna kontras tinggi untuk *multi-scanner RSSI overlay*.
4. **Tipografi, Label Netral & Kontrak Baris Kompak**:
   - `Geist` + `Geist Mono` (`tabular-nums` wajib di seluruh angka live, MAC, RSSI, hex, dan sumbu grafik; input mobile $\ge 16\text{px}$).
   - **Label Teknis Netral**: Hanya label teknis ringkas (`All Gateways`, `FIFO Stream`, `Unique Beacons`, `Dropped Data`, `Gateways`, `Raw 44B`, `Export CSV`, `Export Excel`) tanpa teks percakapan tambahan.
   - **Kontrak Baris Kompak**: Header kartu `Unique Beacons` (MAC, *strongest gateway chip* + pill `+N`, `RSSI`, `Frames`, `Last seen`), strip sesi, dan segmen byte `Raw 44B` dikunci dengan `flex-wrap: nowrap; overflow-x: auto; flex-shrink: 0;`.
   - **Concentric Border Radius**: Panel `12px`, kontrol/input `8px`, badge/pill `6px`.
5. **Modul Fungsional Lengkap**:
   - *Collapsible Left Rail* (`232px`/`60px`, *bottom nav* di `< 768px`), *Session Telemetry Ribbon* + *8-Card Enterprise KPI Strip* (mengikuti *scope* aktif).
   - *4-Tab Segmented Inspector*: `FIFO Stream` (`10` baris + on-demand `Raw 44B` drawer), `Unique Beacons` (`10`/halaman + *Scanner Reception Strip* + 13 protokol + `Raw 44B`), `Dropped Data` (8-sel matriks interaktif + `10` baris), dan `Gateways` (armada *auto-discovered* + alias/zone + `Ping`, `Identify`, `Reboot`).
   - *Dual High-DPI Canvas 2D Charts*: `Per-Beacon RSSI Telemetry (-10..-100 dBm)` (*Searchable MAC Combobox*, `10s`/`60s`, `Last/Min/Max/Avg`, gap `> 2s`, **Multi-Scanner Overlay**, `Export Excel`) & `60s Real-Time Performance Telemetry`.
   - *Slide-Over Drawers*: **Broker Profiles** (`mqtt`/`mqtts`, `topic_prefixes`, TLS/CA/mTLS) & **Filter Rules**.

---

## 8. Standar Penulisan Kode (ISO/IEC 25010) & Kebijakan Mutlak Zero-Comment Web UI/UX

### A. Standar Clean Code Backend Rust (ISO/IEC 25010 — Analysability & Modularity)

Agar setiap berkas mudah dianalisis oleh programmer pemula sekalipun tanpa memerlukan blok komentar panjang:

1. **Self-Documenting Naming & Domain Newtypes**: Gunakan tipe domain eksplisit (`TopicPrefix`, `GatewayId`, `MacAddress`, `RssiDbm`, `EpochSec`) dan nama fungsi kata kerja presisi (`parse_ibeacon_ad`, `evict_stale_raw_device`, `verify_ws_origin`) sehingga alur eksekusi terbaca jelas tanpa penjelasan tambahan.
2. **Fungsi Kecil & Alur Datar (*Guard Clauses*)**: Target maksimal **$\le 45$ baris** per fungsi, satu tanggung jawab per fungsi, gunakan *early return* (`?` dan guard clause) untuk menjaga kedalaman indentasi $\le 3$ level, dan pisahkan *pure logic* dari *I/O async task*.
3. **Komentar Backend Minimalis & Padat**: Dilarang menulis komentar panjang/bertele-tele atau komentar yang sekadar mengulang nama fungsi. Komentar hanya diizinkan maksimal 1 baris padat untuk fakta non-jelas (contoh: offset byte protokol 44B atau alasan *security boundary*).
4. **Gerbang Kualitas Otomatis**: Wajib lolos `cargo fmt --check`, `cargo clippy -- -D warnings`, dan `#![forbid(unsafe_code)]`.

### B. Kebijakan Mutlak Zero-Comment pada Seluruh Kode Web UI/UX

1. **0% Komentar di Source Web**: Seluruh berkas antarmuka di bawah `resources/views/**/*.html` (MiniJinja), `resources/css/**/*.css`, dan `resources/ts/**/*.ts` **dilarang keras mengandung komentar apa pun** (`<!-- ... -->`, `{# ... #}`, `/* ... */`, maupun `// ...`). Struktur semantik HTML, nama kelas CSS, dan nama fungsi TypeScript harus menjelaskan dirinya sendiri secara bersih.
2. **Output Bundel Produksi Bersih**: `vite.config.ts` mengaktifkan `esbuild: { legalComments: 'none' }` agar bundel terkompilasi bebas komentar pihak ketiga.
3. **Verifikasi Otomatis (`tests/ui_cleanliness_test.rs`)**: Pengujian otomatis dalam `cargo test` memindai setiap file di `resources/views/`, `resources/css/`, dan `resources/ts/` dan langsung menggagalkan pengujian jika menemukan pola komentar apa pun.

---

## 9. Spesifikasi Lengkap `.env` (HTTP/HTTPS, MQTT/MQTTS, DB & Pipeline)

Seluruh pengaturan sistem dipusatkan di `.env` (dengan template lengkap `.env.example`) dan dimuat melalui satu struct strongly-typed `AppConfig` di `src/config.rs` saat startup dengan validasi *fail-fast*.

### Aturan Dual-Transport Otomatis via `.env`

- **HTTP $\leftrightarrow$ HTTPS**:
  - Mode *Direct Native TLS*: set `APP_SCHEME=https`, `SERVER_TLS_ENABLED=true`, `SERVER_TLS_CERT_PATH`, dan `SERVER_TLS_KEY_PATH` (Rust melayani HTTPS + WSS langsung via `rustls`).
  - Mode *Behind Reverse Proxy (Nginx/Cloudflare/Caddy)*: set `APP_SCHEME=https`, `SERVER_TLS_ENABLED=false`, `FORCE_HTTPS=true`, dan `TRUSTED_PROXIES=...`.
  - Di sisi browser (`ws_viewport.ts`), protokol WebSocket otomatis mengikuti skema halaman (`window.location.protocol === 'https:' ? 'wss:' : 'ws:'`), dan cookie sesi otomatis berflag `Secure` saat `APP_SCHEME=https` atau `SESSION_SECURE_COOKIE=true`.
- **MQTT $\leftrightarrow$ MQTTS**:
  - Cukup ubah `MQTT_SCHEME=mqtt` (`MQTT_PORT=1883`) atau `MQTT_SCHEME=mqtts` (`MQTT_PORT=8883`, plus `MQTT_TLS_VERIFY=true` dan opsional `MQTT_TLS_CA_CERT_PATH` / mTLS cert). Saat aplikasi menyala, profil broker dari `.env` langsung disinkronkan sebagai koneksi awal sehingga sistem segera aktif tanpa konfigurasi ulang manual.

### Blueprint Lengkap `.env.example`

```dotenv
# ==============================================================================
# 1. APPLICATION & HTTP / HTTPS SERVER
# ==============================================================================
APP_NAME="Cubeacon Telemetry"
APP_ENV=local
APP_KEY=base64:GENERATE_32_BYTE_RANDOM_KEY_HERE
APP_DEBUG=false
APP_TIMEZONE=Asia/Jakarta

APP_SCHEME=http
APP_HOST=127.0.0.1
APP_PORT=8000
APP_URL=http://127.0.0.1:8000

SERVER_TLS_ENABLED=false
SERVER_TLS_CERT_PATH=storage/certs/server.crt
SERVER_TLS_KEY_PATH=storage/certs/server.key
FORCE_HTTPS=false
TRUSTED_PROXIES=127.0.0.1
HSTS_MAX_AGE=31536000

# ==============================================================================
# 2. SESSION, AUTHENTICATION & WEB SECURITY
# ==============================================================================
SESSION_COOKIE_NAME=cubeacon_session
SESSION_TTL_MINUTES=480
SESSION_SECURE_COOKIE=auto
SESSION_SAME_SITE=lax
CORS_ALLOWED_ORIGINS=http://127.0.0.1:8000
CSP_ENABLED=true

ADMIN_DEFAULT_NAME=Administrator
ADMIN_DEFAULT_EMAIL=admin@cubeacon.local
ADMIN_DEFAULT_PASSWORD=change_this_strong_password

# ==============================================================================
# 3. DATABASE (SQLITE DEFAULT / POSTGRESQL 15+ COMPATIBLE)
# ==============================================================================
DB_CONNECTION=sqlite
DB_SQLITE_PATH=storage/database/telemetry.sqlite

DB_HOST=127.0.0.1
DB_PORT=5432
DB_DATABASE=cubeacon_analytics
DB_USERNAME=postgres
DB_PASSWORD=
DB_SSLMODE=prefer
DB_POOL_MAX_CONNECTIONS=16

# ==============================================================================
# 4. MQTT / MQTTS CLIENT & MULTI-GATEWAY TOPIC PREFIXES
# ==============================================================================
MQTT_ENABLED=true
MQTT_BROKER_NAME="Primary Broker"
MQTT_SCHEME=mqtt
MQTT_HOST=broker.example.com
MQTT_PORT=1883
MQTT_TOPIC_PREFIXES=ar
MQTT_USERNAME=
MQTT_PASSWORD=
MQTT_CLIENT_ID_PREFIX=cubeacon_dash
MQTT_QOS=1
MQTT_KEEPALIVE_SEC=30
MQTT_CLEAN_SESSION=true
MQTT_MAX_PACKET_BYTES=16384
MQTT_RECONNECT_MIN_MS=1000
MQTT_RECONNECT_MAX_MS=30000
MQTT_ALLOW_LOCALHOST=false

MQTT_TLS_VERIFY=true
MQTT_TLS_CA_CERT_PATH=
MQTT_TLS_CLIENT_CERT_PATH=
MQTT_TLS_CLIENT_KEY_PATH=

# ==============================================================================
# 5. TELEMETRY PIPELINE, SSR PACING & FLEET LIMITS
# ==============================================================================
TELEMETRY_WORKER_SHARDS=0
TELEMETRY_CHANNEL_CAPACITY=16384
TELEMETRY_MAX_GATEWAYS=256
TELEMETRY_MAX_UNIQUE_DEVICES=5000
TELEMETRY_GATEWAY_RATE_LIMIT_PPS=5000
TELEMETRY_HB_STALE_MULTIPLIER=3

TELEMETRY_WS_TICK_MIN_MS=150
TELEMETRY_WS_TICK_MAX_MS=500
TELEMETRY_WS_MAX_CONN_PER_USER=5

TELEMETRY_FILTER_RSSI_MIN=-100
TELEMETRY_FILTER_UUID=
TELEMETRY_FILTER_MAJORS=
TELEMETRY_FILTER_REJECT_UNKNOWN=false
TELEMETRY_FILTER_MAX_DRIFT_SEC=300
```

---

## 10. Tahapan Implementasi Pure Laravel Rust + Native SSR (Step-by-Step)

1. **Fase 1 — Upgrade Toolchain, Scaffold Pure Laravel Rust, `.env.example` & `design-system.md`**
   - Upgrade Rust ke `1.99+` (`rustup update stable`), pasang unified `laravel` CLI, lalu scaffold aplikasi **100% Pure Laravel Rust** (`laravel new` `--rust`) di `D:\program\rust\laravel\analitics-dashbord`.
   - Konfigurasi `Cargo.toml` (`minijinja`, `reverb`, `encryption`, `database-sqlite`, `database-postgres`, `axum-server` + `tls-rustls`, `rumqttc`, `rustls`, `flume`, `ahash`, `compact_str`, `dashmap`, `rust_xlsxwriter`).
   - Buat `.env.example`, `.env`, dan `src/config.rs` (typed loader seluruh variable HTTP/HTTPS, MQTT/MQTTS, DB, dan Pipeline), serta `vite.config.ts` (`esbuild.legalComments = "none"`).
   - Tulis `design-system.md` sebelum menulis markup atau CSS apa pun.
2. **Fase 2 — Security Core, Topic Prefix Guard & Stack-Allocated 44B BLE Decoder (`#![forbid(unsafe_code)]`)**
   - Implementasi `src/security/` (`ssrf.rs`, `topic_guard.rs`, `crypto_box.rs`, `cmd_signer.rs`, `csv_sanitizer.rs`) dan `src/telemetry/` (`frame44.rs`, `ble_decoder.rs` 13 protokol) mengikuti standar ISO/IEC 25010 (fungsi $\le 45$ baris, domain newtypes, minim komentar padat).
   - Verifikasi `cargo test` dengan vektor hex resmi `docs.html` serta uji batas memori (*malformed AD*, *truncated frame*, *XSS URL*, *wildcard abuse*, dan *SSRF IP blocklist*).
3. **Fase 3 — 4-Stage MQTT Pipeline (`mqtt`/`mqtts`), Sharded Workers, `MiniJinja` Viewport SSR, Exporter & Simulator**
   - Implementasi `mqtt_client.rs` (`mqtt` & `mqtts` + `bytes::Bytes`), `workers.rs` (sharded + `AtomicU64`), `gateway_fleet.rs`, `registry.rs` (`DashMap` 64-shard Tiered-LRU + `by_gateway`), `aggregator.rs`, `ssr_renderer.rs` (`MiniJinja` + `ahash`), `broadcaster.rs` (`ws`/`wss` 2-slot bounded adaptive), `export/` (chunked CSV/XLSX), serta `src/bin/ble_simulator.rs`.
4. **Fase 4 — Migrations, Typed Models, Dual HTTP/HTTPS Listener, RBAC & PostgreSQL Compatibility**
   - Buat migrasi database Rust (`database/migrations/` kompatibel SQLite & PostgreSQL 15+), `src/models/`, middleware RBAC/Security Headers/HTTPS Redirect, handlers SSR (`dashboard.rs`, `brokers.rs`, `gateways.rs`, `filters.rs`, `exports.rs`, `auth.rs`), serta listener HTTP/HTTPS di `src/main.rs`.
   - Verifikasi lengkap lewat `cargo test` & `cargo clippy -- -D warnings`.
5. **Fase 5 — Template `MiniJinja` & Lean TypeScript (100% Zero-Comment) + `design-system.md`**
   - Implementasi seluruh file di `resources/views/`, `resources/css/`, dan `resources/ts/` dengan **0 komentar** (`<!-- -->`, `{# #}`, `/* */`, `//` dilarang total), dilengkapi `tests/ui_cleanliness_test.rs`.
   - Sinkronkan `design-system.md` pada setiap ubahan UI/CSS.
6. **Fase 6 — Stress Test 10.000–20.000+ pkt/s, Uji HTTP/HTTPS + MQTT/MQTTS & Audit Browser Enterprise**
   - Uji mode `http` + `mqtt` maupun `https` (`wss`) + `mqtts` via konfigurasi `.env` + `ble_simulator` multi-gateway (`10.000+ pkt/s`).
   - Audit langsung di browser pada viewport Desktop (`1440×900`), Tablet (`768×1024`), dan Mobile (`390×844`) dalam **Dark Mode** dan **Light Mode**, memverifikasi `< 30 MB` RAM browser, `60 FPS`, auto-discovery multi-gateway, grafik *multi-scanner RSSI overlay*, alignment, kontras WCAG AA, zero clipping/overflow, kontrak baris kompak, ekspor CSV/XLSX, serta kendali gateway.

---

## 11. Checklist Verifikasi Kualitas, Keamanan & Enterprise Finish Gate

- [ ] **Standar Kode ISO/IEC 25010**: Seluruh kode Rust modular, fungsi ringkas ($\le 45$ baris), penamaan *self-documenting*, minim komentar panjang, lolos `cargo fmt --check` & `cargo clippy -- -D warnings`.
- [ ] **100% Zero-Comment Web UI/UX**: Seluruh file `.html`, `.css`, dan `.ts` di `resources/` serta hasil build Vite bebas komentar 100%, terverifikasi otomatis oleh `tests/ui_cleanliness_test.rs`.
- [ ] **`.env` Lengkap & Dual-Transport Ready**: Seluruh variable tertata di `.env` / `.env.example` dan divalidasi `src/config.rs`; mendukung penuh **HTTP & HTTPS (`WS` & `WSS`)** serta **MQTT & MQTTS** tanpa ubah kode.
- [ ] **100% Pure Laravel Rust + Native SSR (0% PHP, 0 KB Virtual DOM)**: Satu binary native Rust tunggal; `MiniJinja` (auto-escaped) + `idiomorph`; `#![forbid(unsafe_code)]`.
- [ ] **Beban Client Konstan $O(1)$ pada Banjir Data MQTT**: Teruji stabil pada **10.000+ pkt/s** dengan RAM tab browser `< 30 MB`, DOM konstan (`10` item), dan **60 FPS**.
- [ ] **Prefix-Driven Multi-Gateway Auto-Discovery & Anti-Sawtooth**: Subscribe `<prefix>/data/+`, `<prefix>/info/+/status`, `<prefix>/hb`, `<prefix>/res/+`; atribusi `by_gateway` & grafik RSSI overlay multi-scanner.
- [ ] **Continuous Always-On Stream**: Tanpa tombol `Start Test` / `Stop Test`; pembacaan berjalan terus-menerus selama dashboard terbuka.
- [ ] **Portabilitas SQLite & PostgreSQL 15+**: Seluruh migrasi & query typed Rust kompatibel identik di SQLite dan PostgreSQL.
- [ ] **Keamanan Zero-Trust End-to-End**: `rustls` TLS/mTLS, Anti-SSRF/DNS-Rebinding, isolasi topik + rate limit per-gateway, SHA-256 `last_cmd_seq`, Origin guard anti-CSWSH, formula-injection neutralization CSV/XLSX, serta audit browser enterprise lulus sempurna.
