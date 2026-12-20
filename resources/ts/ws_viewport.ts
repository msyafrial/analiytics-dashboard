import { Idiomorph } from 'idiomorph';

export interface ViewportIntentPayload {
  scope?: string;
  active_tab?: 'fifo' | 'unique' | 'ibeacon' | 'dropped' | 'gateways' | 'readers';
  search_query?: string;
  unique_page?: number;
  drop_reason_filter?: number;
  toggle_mac?: string;
  toggle_ibeacon?: string;
  toggle_beacon?: string;
  toggle_frame?: string;
  toggle_raw?: string;
  rssi_mac?: string;
  rssi_window_sec?: number;
  rssi_overlay_all?: boolean;
  mac_combobox_query?: string;
}

export interface PerfPoint {
  ts_ms: number;
  total_pps: number;
  accepted_pps: number;
  dropped_pps: number;
  unique_macs: number;
}

export interface ScannerCurve {
  gateway_key: string;
  color_index: number;
  points: Array<{ ts_ms: number; rssi: number | null }>;
  last_rssi: number;
  min_rssi: number;
  max_rssi: number;
  avg_rssi: number;
}

export interface RssiSeriesPayload {
  mac: string;
  window_sec: number;
  step_ms: number;
  visible_slots: number;
  last_rssi: number | null;
  min_rssi: number | null;
  max_rssi: number | null;
  avg_rssi: number | null;
  curves: ScannerCurve[];
}

export interface DeltaEnvelope {
  kind: 'telemetry_delta' | 'toast';
  fragments?: Record<string, string>;
  perf_60s?: PerfPoint[];
  rssi_series?: RssiSeriesPayload | null;
  active_scope?: string;
  active_tab?: string;
  level?: string;
  message?: string;
}

export class TelemetrySocketClient {
  private ws: WebSocket | null = null;
  private retryMs = 1000;
  private closed = false;
  private readonly onDelta: (msg: DeltaEnvelope) => void;
  private readonly wsEndpoint: string;

  constructor(onDelta: (msg: DeltaEnvelope) => void, wsEndpoint = '/ws/telemetry') {
    this.onDelta = onDelta;
    this.wsEndpoint = wsEndpoint;
  }

  connect(): void {
    if (this.closed) return;
    const wsUrl = new URL(this.wsEndpoint, location.href);
    wsUrl.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const sock = new WebSocket(wsUrl.href);
    this.ws = sock;

    sock.onopen = () => {
      this.retryMs = 1000;
    };

    sock.onmessage = (ev) => {
      try {
        const parsed = JSON.parse(ev.data) as DeltaEnvelope;
        if (parsed.kind === 'telemetry_delta' && parsed.fragments) {
          this.morphFragments(parsed.fragments);
        }
        this.onDelta(parsed);
      } catch (_err) {
      }
    };

    sock.onclose = () => {
      this.ws = null;
      if (!this.closed) {
        const wait = this.retryMs;
        this.retryMs = Math.min(this.retryMs * 2, 15000);
        window.setTimeout(() => this.connect(), wait);
      }
    };
  }

  sendIntent(intent: ViewportIntentPayload): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(intent));
    }
  }

  private morphFragments(fragments: Record<string, string>): void {
    const targets: Record<string, string> = {
      command_bar_status: 'commandBarStatus',
      kpi_grid: 'kpiGrid',
      analytics_strip: 'analyticsStrip',
      inspector_body: 'inspectorBody',
      mac_options: 'macOptions',
    };

    for (const [key, html] of Object.entries(fragments)) {
      const domId = targets[key];
      if (!domId) continue;
      const el = document.getElementById(domId);
      if (el) {
        Idiomorph.morph(el, html, {
          morphStyle: 'innerHTML',
          ignoreActiveValue: true,
        });
      }
    }
  }
}

