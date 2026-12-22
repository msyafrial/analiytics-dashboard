import { Idiomorph } from 'idiomorph';

export interface ViewportIntentPayload {
  scope?: string;
  scopes?: string[];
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
  prox_window_sec?: number;
  prox_hysteresis_db?: number;
  prox_confirm_sec?: number;
  prox_fast_switch_db?: number;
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

export interface ProximityConfig {
  window_sec: number;
  hysteresis_db: number;
  confirm_sec: number;
  fast_switch_db: number;
  stale_after_sec: number;
  stale_penalty_db: number;
}

export interface ProximityCurve {
  node_id: string;
  color_index: number;
  last_score: number | null;
  window_packets: number;
  points: Array<{ ts_ms: number; score: number | null; packets: number }>;
}

export interface ProximityWinnerSlot {
  ts_ms: number;
  winner: string | null;
  color_index: number | null;
  switched: boolean;
}

export interface ProximityNodeSummary {
  node_id: string;
  rank: number;
  color_index: number | null;
  is_winner: boolean;
  last_score: number | null;
  delta_vs_winner: number | null;
  window_packets: number;
  win_secs_60s: number;
}

export interface ProximitySeriesPayload {
  mac: string;
  config: ProximityConfig;
  visible_slots: number;
  current_winner: string | null;
  winner_color_index: number | null;
  winner_score: number | null;
  runner_up_delta: number | null;
  switches_60s: number;
  winners: ProximityWinnerSlot[];
  curves: ProximityCurve[];
  nodes: ProximityNodeSummary[];
}

export interface DeltaEnvelope {
  kind: 'telemetry_delta' | 'toast';
  fragments?: Record<string, string>;
  perf_60s?: PerfPoint[];
  rssi_series?: RssiSeriesPayload | null;
  proximity_series?: ProximitySeriesPayload | null;
  active_scope?: string;
  active_tab?: string;
  level?: string;
  message?: string;
}

export function filterScopeMenuOptions(): void {
  const input = document.getElementById('fleetScopeSearch') as HTMLInputElement | null;
  const list = document.getElementById('fleetScopeList');
  if (!list) return;
  const q = (input?.value ?? '').trim().toLowerCase();
  let visible = 0;
  list.querySelectorAll<HTMLElement>('[data-scope-key]').forEach((row) => {
    const key = (row.dataset.scopeKey ?? '').toLowerCase();
    const lbl = (row.dataset.scopeLabel ?? '').toLowerCase();
    const match = !q || key.includes(q) || lbl.includes(q);
    row.hidden = !match;
    if (match) visible += 1;
  });
  const empty = document.getElementById('fleetScopeEmpty');
  if (empty) empty.hidden = visible > 0;
}

export class TelemetrySocketClient {
  private ws: WebSocket | null = null;
  private retryMs = 1000;
  private closed = false;
  private readonly onDelta: (msg: DeltaEnvelope) => void;
  private readonly wsEndpoint: string;
  private pendingScope: string | null = null;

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
        if (parsed.active_scope && this.pendingScope !== null) {
          if (parsed.active_scope === this.pendingScope) {
            this.pendingScope = null;
          }
        }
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

  setPendingScope(scope: string | null): void {
    this.pendingScope = scope;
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
        const scopeListBefore =
          domId === 'commandBarStatus' ? document.getElementById('fleetScopeList') : null;
        const savedScrollTop = scopeListBefore ? scopeListBefore.scrollTop : 0;
        Idiomorph.morph(el, html, {
          morphStyle: 'innerHTML',
          ignoreActiveValue: true,
          callbacks: {
            beforeAttributeUpdated: (attrName, node) => {
              if (!(node instanceof Element)) return true;
              if (attrName === 'hidden' && node.id === 'fleetScopeMenu') return false;
              if (attrName === 'aria-expanded' && node.id === 'fleetScopeToggle') return false;
              if (
                this.pendingScope !== null &&
                attrName === 'checked' &&
                node.hasAttribute('data-scope-check')
              ) {
                return false;
              }
              return true;
            },
            beforeNodeMorphed: (oldNode) => {
              if (oldNode instanceof Element && oldNode.id === 'fleetScopeSearch') {
                return false;
              }
              if (
                this.pendingScope !== null &&
                oldNode instanceof Element &&
                oldNode.id === 'fleetScopeSummary'
              ) {
                return false;
              }
              return true;
            },
          },
        });
        if (domId === 'commandBarStatus') {
          filterScopeMenuOptions();
          const scopeListAfter = document.getElementById('fleetScopeList');
          if (scopeListAfter) scopeListAfter.scrollTop = savedScrollTop;
        }
      }
    }
  }
}

