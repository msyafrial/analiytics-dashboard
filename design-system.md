# Design System: Cubeacon Multi-Gateway Telemetry & Analytics

## 1. Aesthetic Direction & Principles
- **Reference Caliber**: Linear, Datadog, Cloudflare Radar, Cisco Meraki Enterprise Operations.
- **Continuous Stream**: Always-on telemetry surface (`0` Start/Stop buttons, `0` conversational badges).
- **Neutral Technical Copy**: Concise, objective identifiers only (`All Gateways`, `All Readers`, `Reader`, `Low Battery (≤50%)`, `Weak Signal (≤-85)`, `Active (5s)`, `Avg (60s)`, `Peak (60s)`, `Signal Bands`, `Protocol Mix`, `Major Groups`, `FIFO Stream`, `Unique Beacons`, `Unique iBeacons`, `Gateways`, `Readers`, `Raw 44B`, `Filter`, `Reset View`, `Export CSV`, `Export Excel`, `Ping`, `Identify`, `Reboot`, `10s`, `60s`).
- **One Accent Discipline**: Single primary sky accent (`--accent`) reserved for active states, interactive focus, and live stream indicators; uniform neutral surfaces across KPI cards.

---

## 2. Color Tokens (`oklch` Semantic Architecture)

### Dark Theme (`:root`, Default)
| Token | Value | Hex Fallback / Role |
| :--- | :--- | :--- |
| `--bg-canvas` | `oklch(0.145 0.014 260)` | `#090B10` Application backdrop |
| `--bg-surface-1` | `oklch(0.180 0.016 258)` | `#0F1219` Primary cards, rail, command bar |
| `--bg-surface-2` | `oklch(0.215 0.018 256)` | `#151A24` Nested panels, table headers, tabs |
| `--bg-elevated` | `oklch(0.252 0.020 254)` | `#1C2230` Drawers, popovers, command palette |
| `--border-hairline` | `oklch(1 0 0 / 0.08)` | `1px` crisp frame divider |
| `--border-strong` | `oklch(1 0 0 / 0.16)` | Interactive input/button border |
| `--text-primary` | `oklch(0.955 0.008 250)` | `#F1F5F9` Primary headings & values |
| `--text-secondary` | `oklch(0.710 0.020 250)` | `#94A3B8` Labels & table captions |
| `--text-muted` | `oklch(0.550 0.020 250)` | `#64748B` Subtle metadata & timestamps |

### Light Theme (`html[data-theme="light"]`, WCAG AA >= 4.5:1)
| Token | Value | Hex Fallback / Role |
| :--- | :--- | :--- |
| `--bg-canvas` | `oklch(0.980 0.004 250)` | `#F8FAFC` Application backdrop |
| `--bg-surface-1` | `oklch(1.000 0 0)` | `#FFFFFF` Primary cards, rail, command bar |
| `--bg-surface-2` | `oklch(0.955 0.008 250)` | `#F1F5F9` Nested panels, table headers |
| `--bg-elevated` | `oklch(1.000 0 0)` | `#FFFFFF` Drawers & modals with hairline |
| `--border-hairline` | `oklch(0.220 0.020 255 / 0.10)` | `#E2E8F0` `1px` crisp frame divider |
| `--border-strong` | `oklch(0.220 0.020 255 / 0.22)` | `#CBD5E1` Interactive border |
| `--text-primary` | `oklch(0.205 0.028 258)` | `#0F172A` Primary headings & values (>= 14:1 on white) |
| `--text-secondary` | `oklch(0.440 0.025 255)` | `#475569` Labels & captions (>= 7:1 on white) |
| `--text-muted` | `oklch(0.520 0.022 252)` | `#64748B` Metadata (>= 4.6:1 on white) |

### Brand, Status & Telemetry Accents
| Token | Value | Role |
| :--- | :--- | :--- |
| `--accent` | `#0EA5E9` | Primary brand interactive accent (Sky 500) |
| `--accent-soft` | `oklch(0.68 0.15 232 / 0.14)` | Active pill/tab highlight fill |
| `--accent-text` | `#0284C7` (Light) / `#38BDF8` (Dark) | Contrast-safe accent link/text |
| `--good` | `#10B981` (Dark) / `#059669` (Light) | Online / Strong RSSI / Accepted |
| `--warn` | `#F59E0B` (Dark) / `#D97706` (Light) | Stale HB / Medium RSSI |
| `--bad` | `#F43F5E` (Dark) / `#E11D48` (Light) | Offline / Weak RSSI / Dropped / Alarm |
| `--proto-apple` | `#38BDF8` | iBeacon micro-dot (`6px`) |
| `--proto-eddy` | `#34D399` | Eddystone UID/URL/TLM micro-dot (`6px`) |
| `--proto-moko` | `#A78BFA` | MOKO Smart BXP schemas micro-dot (`6px`) |
| `--proto-minew` | `#FB923C` | Minew BeaconPlus V005 schemas micro-dot (`6px`) |
| `--proto-raw` | `#94A3B8` | Raw BLE fallback micro-dot (`6px`) |

### Multi-Scanner RSSI Overlay Palette (4 Max Distinct Curves)
1. Scanner 1 / Primary: `#0EA5E9` (Sky)
2. Scanner 2: `#10B981` (Emerald)
3. Scanner 3: `#F59E0B` (Amber)
4. Scanner 4: `#A855F7` (Violet)

### Theme Default & Transition Suppression
First visit defaults to **Dark Operations Mode** (`:root`); Light Mode (`html[data-theme="light"]`) activates explicitly via `localStorage.getItem('cb_theme') === 'light'` so enterprise dashboards never flash light on OS-light browsers. Toggle sets `html.theme-switching` for 1 animation frame (`transition: none !important`) to eliminate flash across dense tables and Canvas charts.

### Scrollbar Hygiene & Chart Telemetry Surfaces
Horizontal flex telemetry strips (`.cmd-status-strip`, `.session-ribbon`, `.coverage-row`, `.rssi-meta-strip`, `.scanner-strip`, `.slot-head`, `.raw-strip`, `.raw-full`, `.drop-filter-strip`, `.tab-bar`, `.uc-head`) suppress native OS scrollbar chrome (`scrollbar-width: none` + `::-webkit-scrollbar { display: none; }`) while preserving touch/wheel horizontal scroll (`overflow-x: auto; flex-wrap: nowrap; flex-shrink: 0;`). Data tables (`.table-scroll`), dropdowns, and drawers use `6px` subtle themed scrollbars (`--border-strong`).

Both HTML5 Canvas 2D charts use Task-Manager grids (fixed right-aligned time slots), floating hover tooltips (`.chart-tooltip`), and Fritsch-Carlson Monotone Cubic splines with subtle area gradients:
- **Throughput & Stream Velocity (60s)**: `-60s .. Now` time axis ticks, hover crosshair + `.chart-tooltip` (`Total`, `Accepted`, `Dropped`, `Active`).
- **Multi-Scanner RSSI Overlay**: `-10..-100 dBm` grid (major solid `-10/-40/-70/-100`, minor dashed `-25/-55/-85`), 4 equal vertical time-interval gridlines with relative X-axis ticks (`-60s`, `-45s`, `-30s`, `-15s`, `Now` on `60s`; `-10s`, `-7.5s`, `-5s`, `-2.5s`, `Now` on `10s`), uniform `250ms` (`10s`) / `1000ms` (`60s`) server buckets, 60 FPS sub-slot horizontal conveyor glide (`prefers-reduced-motion` pauses glide cleanly), floating hover tooltip (`.chart-tooltip`), deterministic gateway colors, first-seen beacon ordering with 60s stale BLE eviction, and a dedicated `#rssiExportBtn` (`Excel`, `.btn-secondary.btn-sm`) inside `.rssi-controls-right` wired to `/export/rssi.xlsx` (`/reader/export/rssi.xlsx` with `overlay=true|false`) producing 2 sheets (`RSSI Chart Data` and `RSSI Summary`) backed by full un-averaged raw MQTT packets for the currently pinned beacon (up to 60s / 10,000 samples).
- **Nearest Gateway / Reader Analysis (1Hz)**: full-width `.proximity-panel` below `.charts-grid` on `/` and `/reader` featuring 4 web-adjustable `.prox-field` controls inside `.prox-controls` (`Window` default `5s`, `Hyst` default `2.5 dB`, `Confirm` default `2s`, `Fast` default `8 dB`, `height: 29px`, `16px` mobile input font), a single-row `#proxStatsStrip` displaying `.prox-winner-chip`, runner-up delta, 60s switch count, and Top-5 strongest RSSI node scores, a `210px` Canvas 2D chart (`-10..-100 dBm`, `-60s..Now`) plotting the Top-5 strongest RSSI curves with an `8px` segmented Winner Timeline Bar, dashed switch markers, and hover tooltip, plus a scrollable `.prox-table-wrap` / `.prox-table` (`max-height: 184px`) listing **all** active detected readers/gateways (ranked by strongest RSSI with `.lg-dot-muted` beyond Top-5 and `.is-winner` highlight).

### Real-Time Bounded Analytics Strip (`.analytics-grid` & `.analytics-card`)
Three-column responsive bento row (`repeat(3, minmax(0, 1fr))` desktop, 2-column `<= 1200px`, 1-column `< 768px`) replacing lifetime cumulative counters with sliding 60s metrics:
- **Signal Bands**: live active beacon RSSI distribution (`>= -60 dBm`, `-61..-72`, `-73..-84`, `<= -85 dBm`) using `.bar-good`, `.bar-accent`, `.bar-warn`, `.bar-bad`.
- **Protocol Mix / Major Groups**: active share by decoded protocol (`/` using `.bar-apple`, `.bar-eddy`, `.bar-moko`, `.bar-minew`, `.bar-raw`) or top active iBeacon Major groups (`/reader`).
- **Scanner / Reader Coverage & Load (60s)**: `1x` vs `2+` multi-scanner coverage ratio (`.coverage-row`) and top-3 active nodes by real-time throughput share.

---

## 3. Typography & Tabular Numerics
- **UI Sans Stack**: `'Geist', 'Inter', ui-sans-serif, system-ui, -apple-system, sans-serif`
- **Telemetry Mono Stack**: `'Geist Mono', 'JetBrains Mono', ui-monospace, SFMono-Regular, monospace`
- **Tabular Rule**: `font-variant-numeric: tabular-nums;` mandatory on all KPI values, MAC addresses, RSSI dBm readouts, frame/packet counts, byte offsets, hex payloads, timestamps, and chart axis ticks.
- **Mobile Input Floor**: All form inputs and search fields render at `font-size: 16px` below `768px` to prevent iOS Safari zoom.

---

## 4. Layout, Concentric Radii & Compact Row Contracts
- **Navigation Shell**:
  - `>= 1024px`: Left Rail (`232px`) + sticky `56px` Command Bar.
  - `768px - 1023px`: `60px` icon rail + wrapping Command Bar controls (`<= 1200px`: 3-col KPI grid, stacked charts).
  - `< 768px`: Compact Top Bar + 2-col KPI grid + fixed Bottom Navigation Bar (`56px` height, safe-area inset aware).
- **Concentric Border Radii**:
  - Panels, cards, modals: `12px` (`--radius-panel`)
  - Controls, buttons, inputs, tabs: `8px` (`--radius-control`)
  - Pills, micro-badges, byte cells: `6px` (`--radius-badge`)
- **Compact Component Row-Count & Table Layout Contracts**:
  - `Unique Beacons` card headers (`.uc-head`), `.slot-head`, `.cmd-status-strip`, `.session-ribbon`, `.scanner-strip`, `.rssi-meta-strip`, `.drop-filter-strip`, `.ibc-reader-cell`, and `.raw-strip` (6-segment `Raw 44B`) enforce:
    `display: flex; flex-wrap: nowrap; overflow-x: auto; flex-shrink: 0;`
    with `min-width: 0` on ancestors so vertical row wrapping never occurs at any desktop/tablet/mobile width.
  - `Multi-Scanner RSSI Overlay` MAC selector (`#macOptions` inside `.combobox-wrap` / `.combobox-list` / `.combobox-item`) renders MAC-only single-line items (`white-space: nowrap`, `min-width: 100%`, `width: max-content`, `max-width: min(260px, calc(100vw - 32px))`, `overflow-x: hidden`), with `width: 208px; max-width: 100%;` below `768px` so the `16px` mobile input and list items never clip or spawn horizontal scrollbars. On `/reader`, `.rssi-head` tightens header spacing (`gap: 6px`, `.panel-title` `13px`, `.rssi-controls-left` `gap: 6px; flex-wrap: nowrap` on desktop and `wrap` below `768px`, `.rssi-controls-right` `gap: 5px`, `.seg-group .seg-btn` `padding: 3px 6px`, `.seg-pill` `padding: 4px 7px; font-size: 11.5px`, `.btn-sm` `padding: 4px 7px; gap: 4px; height: 29px;`), `.combobox-wrap.combobox-sm` narrows the `Major:Minor` selector (`94px` desktop / `152px` mobile, `height: 29px`), and standalone toggle buttons use `.seg-pill` (`height: 29px`, explicit `--bg-surface-2` + `--border-strong` pill surface/border when inactive, `--accent-soft` when `.is-active`). Its `.rssi-meta-strip` displays live RSSI per active scoped gateway along with `avg`, `min`, and `max` dBm locked to a single row (`flex-wrap: nowrap; overflow-x: auto; flex-shrink: 0; scrollbar-width: none;` with `white-space: nowrap; flex-shrink: 0;` on all children), following the top multi-gateway Scope selector directly with no separate `All Scanners` toggle button on `/`.
  - Command bar multi-gateway Scope popover (`.cmd-status-wrap` > `.scope-dropdown-wrap` > `#fleetScopeMenu`) sits outside `.cmd-status-strip`'s `overflow-x: auto` container so checkbox rows never clip vertically, including a client-side `#fleetScopeSearch` input (reset on close, preserved across 1Hz WS morphs) and a vertically scrollable `.scope-options-list` capped at 5 visible rows (`max-height: 158px; overflow-y: auto;`), supporting `All Gateways` and simultaneous multi-gateway selection across KPIs, analytics, throughput, RSSI curves, inspector views, and CSV/XLSX exports (`right: 0; left: auto;` below `768px`).
  - `Unique iBeacons` table (`.ibeacon-table`) keys strictly by `MacAddress` (preserving duplicate `Major:Minor` across distinct MACs) with fixed columns (`174px` MAC Address, `88px` Major, `88px` Minor, `168px` Protocol, `84px` Battery, fluid Reader chip, `96px` Rate, `84px` Seen, `42px` expand toggle) without RSSI in the main row, delegating per-reader RSSI breakdown to its expandable detail row (`.ibeacon-detail-row` + `.scanner-strip`).
  - `FIFO Stream` table (`.fifo-table`) enforces `table-layout: fixed; min-width: 1080px; width: 100%;` with locked column widths (`186px` Time in `YYYY-MM-DD HH:MM:SS.mmm` local millisecond precision, `168px` Gateway, `154px` MAC Address, `172px` Protocol, `88px` RSSI, `158px` PDU/Len, fluid `Decoded Summary` without `Seq` column) and `39px` uniform row height so column geometry stays completely invariant across real-time stream updates.
  - `/reader` `FIFO Stream` table (`.reader-fifo-table`) enforces `table-layout: fixed; min-width: 720px; width: 100%;` with locked column widths (`210px` Time, `160px` Reader, `120px` Major, `120px` Minor, fluid `RSSI`) and `39px` uniform row height, displaying iBeacon telemetry keyed by `(major, minor)` from `rdr/+` (`readerCode` parsed from payload bytes `24..30`) and `CRHC3048` heartbeat status.
  - **Fixed-Height Card Contract**: `.kpi-grid` displays 5 cards evenly (`repeat(5, minmax(0, 1fr))` desktop, 3-col `<= 1200px`, 2-col `< 768px`), with semantic `.kpi-val.tone-good`, `.kpi-val.tone-warn`, and `.kpi-val.tone-bad` colors (`Low Battery (≤50%)` on `/`, `Weak Signal (≤-85)` on `/reader`); `.kpi-card` locks `height: 84px`; `.chart-panel` keeps `min-height: 328px` (stretching cleanly when controls wrap so `-100 dBm` bottom ticks never clip); `.inspector-panel` locks `height: 520px` (`480px` `< 768px`) with `.inspector-body` (`flex: 1; min-height: 0`) delegating vertical scroll to `.table-scroll` (with sticky `thead th`) or `.unique-list` while keeping `.pager-bar` pinned; `/brokers` `.brokers-table-card` (`300px`) and `/audit` `.audit-table-card` (`540px`) lock table card heights identically; `.gateways-table` uses compact `8px` horizontal cell padding and `4px` action gap so all controls fit cleanly at `1440px`.
  - **Scale & Pagination Contracts**: `TELEMETRY_MAX_GATEWAYS` defaults to `1024`; each beacon bounds `by_gateway` sightings to `MAX_GATEWAYS_PER_BEACON = 16` (Top-16 strongest/active scanners). `Unique Beacons`, `Unique iBeacons` (10 rows/page, zero-clone key sort), and `Gateways` (20 rows/page) pin `.pager-bar` inside `.inspector-panel`. `command_bar_status` refreshes live PPS every `3s` (`<= 50` gateways) or `5s` (`> 50` gateways) and immediately on scope, broker, or online-count changes.
- **UI Cleanliness & Zero-Comment Invariant**:
  - All `resources/views/**/*.html`, `resources/css/**/*.css`, `resources/ts/**/*.ts`, and `public/build/*` contain zero comments (`<!-- -->`, `{# #}`, `/* */`, line `//`).
  - Zero `Start Test` / `Stop Test` buttons anywhere in UI; continuous always-on streaming.
  - Strictly aligned with implemented classes in `resources/css/app.css`.

