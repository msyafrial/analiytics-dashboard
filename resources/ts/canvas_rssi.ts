import { traceMonotoneSpline, type SplinePoint } from './canvas_perf';
import type { RssiSeriesPayload, ScannerCurve } from './ws_viewport';

const SERIES_COLORS = [
  '#0EA5E9',
  '#10B981',
  '#F59E0B',
  '#A855F7',
  '#EC4899',
  '#14B8A6',
  '#F97316',
  '#6366F1',
];
const SERIES_TINTS = [
  'rgba(14, 165, 233, 0.16)',
  'rgba(16, 185, 129, 0.12)',
  'rgba(245, 158, 11, 0.12)',
  'rgba(168, 85, 247, 0.12)',
  'rgba(236, 72, 153, 0.12)',
  'rgba(20, 184, 166, 0.12)',
  'rgba(249, 115, 22, 0.12)',
  'rgba(99, 102, 241, 0.12)',
];
const RSSI_MIN_DBM = -100;
const RSSI_MAX_DBM = -10;
const PAD_L = 44;
const PAD_R = 14;
const PAD_T = 16;
const PAD_B = 24;

export class RssiOverlayCanvas {
  private readonly canvas: HTMLCanvasElement;
  private readonly strip: HTMLElement | null;
  private readonly tooltip: HTMLElement | null;
  private series: RssiSeriesPayload | null = null;
  private rafId = 0;
  private hoverIdx = -1;
  private trackedMac = '';
  private trackedWin = 60;
  private newestTs = 0;
  private lastAdvancePerf = 0;
  private readonly reducedMotionQuery: MediaQueryList;
  private readonly emptyText: string;

  constructor(
    canvas: HTMLCanvasElement,
    strip: HTMLElement | null,
    tooltip: HTMLElement | null,
    emptyText = 'Select a MAC address or wait for incoming advertisements',
  ) {
    this.canvas = canvas;
    this.strip = strip;
    this.tooltip = tooltip;
    this.emptyText = emptyText;
    this.reducedMotionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
    this.bindEvents();
    this.scheduleFrame();
  }

  update(payload: RssiSeriesPayload | null | undefined): void {
    const next = payload ?? null;
    if (!next || next.curves.length === 0) {
      this.series = next;
      this.trackedMac = '';
      this.newestTs = 0;
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.renderMetaStrip();
      this.draw();
      return;
    }

    let maxPtTs = 0;
    for (const c of next.curves) {
      const last = c.points[c.points.length - 1];
      if (last && last.ts_ms > maxPtTs) maxPtTs = last.ts_ms;
    }

    const macChanged = next.mac !== this.trackedMac || next.window_sec !== this.trackedWin;
    if (macChanged) {
      this.trackedMac = next.mac;
      this.trackedWin = next.window_sec;
      this.newestTs = maxPtTs;
      this.lastAdvancePerf = performance.now();
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
    } else if (maxPtTs > this.newestTs) {
      this.newestTs = maxPtTs;
      this.lastAdvancePerf = performance.now();
    }

    this.series = next;
    this.renderMetaStrip();
    this.requestDraw();
  }

  setWindow(windowSec: number): void {
    this.trackedWin = windowSec <= 10 ? 10 : 60;
    this.requestDraw();
  }

  requestDraw(): void {
    this.scheduleFrame();
  }

  private bindEvents(): void {
    window.addEventListener('resize', () => this.draw());
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') {
        this.lastAdvancePerf = performance.now();
        this.scheduleFrame();
      }
    });

    this.canvas.addEventListener('mousemove', (ev) => this.handleHover(ev.clientX));
    this.canvas.addEventListener('mouseleave', () => {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.scheduleFrame();
    });
  }

  private scheduleFrame(): void {
    if (this.rafId !== 0) return;
    this.rafId = window.requestAnimationFrame(() => {
      this.rafId = 0;
      this.draw();
      if (
        this.series &&
        this.series.curves.length > 0 &&
        document.visibilityState === 'visible' &&
        !this.reducedMotionQuery.matches &&
        this.hoverIdx < 0
      ) {
        this.scheduleFrame();
      }
    });
  }

  private renderMetaStrip(): void {
    if (!this.strip) return;
    if (!this.series || this.series.curves.length === 0) {
      this.strip.textContent = this.emptyText;
      return;
    }

    const parts: string[] = [];
    for (const c of this.series.curves) {
      const col = SERIES_COLORS[c.color_index % SERIES_COLORS.length];
      parts.push(
        `<span class="legend-item"><i class="lg-dot" style="background:${col}"></i><strong class="mono-num">${escapeHtml(c.gateway_key)}</strong><span class="mono-num">${c.last_rssi} dBm</span></span>`,
      );
    }
    if (this.series.avg_rssi !== null) {
      parts.push(`<span class="mono-num dim-text">avg ${this.series.avg_rssi} dBm</span>`);
    }
    if (this.series.min_rssi !== null) {
      parts.push(`<span class="mono-num dim-text">min ${this.series.min_rssi} dBm</span>`);
    }
    if (this.series.max_rssi !== null) {
      parts.push(`<span class="mono-num dim-text">max ${this.series.max_rssi} dBm</span>`);
    }
    this.strip.innerHTML = parts.join('');
  }

  private draw(): void {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = this.canvas.clientWidth;
    const height = 196;
    if (width < 40) return;

    if (this.canvas.width !== Math.floor(width * dpr) || this.canvas.height !== Math.floor(height * dpr)) {
      this.canvas.width = Math.floor(width * dpr);
      this.canvas.height = Math.floor(height * dpr);
    }
    const ctx = this.canvas.getContext('2d');
    if (!ctx) return;

    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const style = getComputedStyle(document.documentElement);
    const isLight = document.documentElement.dataset.theme === 'light';
    const muted = style.getPropertyValue('--text-muted').trim() || '#64748B';
    const border = style.getPropertyValue('--border-hairline').trim() || 'rgba(148,163,184,0.16)';
    const dotStroke = isLight ? '#ffffff' : '#0f172a';
    const crosshairCol = isLight ? 'rgba(15, 23, 42, 0.32)' : 'rgba(255, 255, 255, 0.36)';

    const plotW = width - PAD_L - PAD_R;
    const plotH = height - PAD_T - PAD_B;
    if (plotW <= 0 || plotH <= 0) {
      ctx.restore();
      return;
    }

    ctx.lineWidth = 1;
    ctx.strokeStyle = isLight ? 'rgba(15, 23, 42, 0.05)' : 'rgba(255, 255, 255, 0.04)';
    ctx.setLineDash([3, 3]);
    for (const minorDbm of [-25, -55, -85]) {
      const y = mapDbmY(minorDbm, plotH);
      ctx.beginPath();
      ctx.moveTo(PAD_L, y);
      ctx.lineTo(PAD_L + plotW, y);
      ctx.stroke();
    }
    ctx.setLineDash([]);

    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = muted;
    ctx.strokeStyle = border;
    ctx.textAlign = 'right';
    ctx.textBaseline = 'middle';

    for (const dbm of [-10, -40, -70, -100]) {
      const y = mapDbmY(dbm, plotH);
      ctx.beginPath();
      ctx.moveTo(PAD_L, y);
      ctx.lineTo(PAD_L + plotW, y);
      ctx.stroke();
      ctx.fillText(String(dbm), PAD_L - 7, y);
    }

    const winSec = this.series?.window_sec ?? this.trackedWin;
    const xLabels =
      winSec <= 10
        ? ['-10s', '-7.5s', '-5s', '-2.5s', 'Now']
        : ['-60s', '-45s', '-30s', '-15s', 'Now'];
    ctx.textBaseline = 'middle';
    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = muted;
    ctx.strokeStyle = border;
    for (let i = 0; i <= 4; i++) {
      const x = PAD_L + (plotW * i) / 4;
      ctx.beginPath();
      ctx.moveTo(x, PAD_T);
      ctx.lineTo(x, PAD_T + plotH);
      ctx.stroke();
      ctx.textAlign = i === 0 ? 'left' : i === 4 ? 'right' : 'center';
      ctx.fillText(xLabels[i], x, PAD_T + plotH + 14);
    }

    if (!this.series || this.series.curves.length === 0) {
      ctx.textAlign = 'center';
      ctx.fillText('No active RSSI samples for selected scope', PAD_L + plotW / 2, PAD_T + plotH / 2);
      ctx.restore();
      return;
    }

    const visibleSlots = this.series.visible_slots || (this.series.window_sec <= 10 ? 40 : 60);
    const stepMs = this.series.step_ms || (this.series.window_sec <= 10 ? 250 : 1000);
    const freezeGlide = this.hoverIdx >= 0 || this.reducedMotionQuery.matches;
    const elapsed = performance.now() - this.lastAdvancePerf;
    const frac = freezeGlide ? 1 : Math.max(0, Math.min(1, elapsed / Math.max(stepMs, 50)));
    const stepX = plotW / Math.max(1, visibleSlots - 1);

    ctx.save();
    ctx.beginPath();
    ctx.rect(PAD_L, PAD_T - 4, plotW, plotH + 8);
    ctx.clip();

    for (const curve of this.series.curves) {
      this.drawCurve(ctx, curve, visibleSlots, stepX, frac, plotW, plotH, isLight);
    }

    ctx.restore();

    const refLen = maxCurveLength(this.series.curves);
    if (this.hoverIdx >= 0 && this.hoverIdx < refLen) {
      const age = refLen - 1 - this.hoverIdx;
      const hx = PAD_L + (visibleSlots - 1 - age + (1 - frac)) * stepX;
      if (hx >= PAD_L && hx <= PAD_L + plotW) {
        ctx.beginPath();
        ctx.setLineDash([3, 3]);
        ctx.strokeStyle = crosshairCol;
        ctx.lineWidth = 1;
        ctx.moveTo(hx, PAD_T);
        ctx.lineTo(hx, PAD_T + plotH);
        ctx.stroke();
        ctx.setLineDash([]);

        for (const curve of this.series.curves) {
          const offset = refLen - curve.points.length;
          const idx = this.hoverIdx - offset;
          const pt = idx >= 0 && idx < curve.points.length ? curve.points[idx] : null;
          if (!pt || pt.rssi === null) continue;
          const color = SERIES_COLORS[curve.color_index % SERIES_COLORS.length];
          const hy = mapDbmY(pt.rssi, plotH);
          ctx.beginPath();
          ctx.arc(hx, hy, 4, 0, Math.PI * 2);
          ctx.fillStyle = color;
          ctx.fill();
          ctx.strokeStyle = dotStroke;
          ctx.lineWidth = 1.6;
          ctx.stroke();
        }
      }
    }

    ctx.restore();
  }

  private drawCurve(
    ctx: CanvasRenderingContext2D,
    curve: ScannerCurve,
    visibleSlots: number,
    stepX: number,
    frac: number,
    plotW: number,
    plotH: number,
    isLight: boolean,
  ): void {
    const len = curve.points.length;
    if (len === 0) return;

    const color = SERIES_COLORS[curve.color_index % SERIES_COLORS.length];
    const tint = SERIES_TINTS[curve.color_index % SERIES_TINTS.length];
    let seg: SplinePoint[] = [];

    const flushSegment = () => {
      if (seg.length === 0) return;
      if (seg.length === 1) {
        ctx.beginPath();
        ctx.arc(seg[0].x, seg[0].y, 3.2, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.fill();
        seg = [];
        return;
      }

      const grad = ctx.createLinearGradient(0, PAD_T, 0, PAD_T + plotH);
      grad.addColorStop(0, tint);
      grad.addColorStop(1, 'rgba(0, 0, 0, 0)');

      ctx.beginPath();
      traceMonotoneSpline(ctx, seg);
      ctx.lineTo(seg[seg.length - 1].x, PAD_T + plotH);
      ctx.lineTo(seg[0].x, PAD_T + plotH);
      ctx.closePath();
      ctx.fillStyle = grad;
      ctx.fill();

      ctx.beginPath();
      traceMonotoneSpline(ctx, seg);
      ctx.strokeStyle = color;
      ctx.lineWidth = isLight ? 2.1 : 1.9;
      ctx.shadowColor = color;
      ctx.shadowBlur = isLight ? 0 : 4;
      ctx.stroke();
      ctx.shadowBlur = 0;
      seg = [];
    };

    for (let i = 0; i < len; i++) {
      const pt = curve.points[i];
      if (pt.rssi === null) {
        flushSegment();
        continue;
      }
      const age = len - 1 - i;
      const x = len === 1
        ? PAD_L + plotW
        : PAD_L + (visibleSlots - 1 - age + (1 - frac)) * stepX;
      seg.push({ x, y: mapDbmY(pt.rssi, plotH) });
    }
    flushSegment();

    const last = curve.points[len - 1];
    if (last && last.rssi !== null) {
      const lx = len === 1
        ? PAD_L + plotW
        : Math.min(PAD_L + plotW, PAD_L + (visibleSlots - 1 + (1 - frac)) * stepX);
      const ly = mapDbmY(last.rssi, plotH);
      ctx.beginPath();
      ctx.arc(lx, ly, 3.4, 0, Math.PI * 2);
      ctx.fillStyle = color;
      ctx.fill();
    }
  }

  private handleHover(clientX: number): void {
    if (!this.series || this.series.curves.length === 0) return;
    const refLen = maxCurveLength(this.series.curves);
    if (refLen === 0) return;

    const rect = this.canvas.getBoundingClientRect();
    const plotW = rect.width - PAD_L - PAD_R;
    const mouseX = clientX - rect.left;
    if (plotW <= 0 || mouseX < PAD_L || mouseX > PAD_L + plotW) {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.scheduleFrame();
      return;
    }

    const visibleSlots = this.series.visible_slots || (this.series.window_sec <= 10 ? 40 : 60);
    const stepX = plotW / Math.max(1, visibleSlots - 1);
    const slotFromLeft = Math.round((mouseX - PAD_L) / stepX);
    const age = visibleSlots - 1 - slotFromLeft;
    const rawIdx = refLen - 1 - age;

    if (rawIdx < 0 || rawIdx >= refLen) {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.scheduleFrame();
      return;
    }

    this.hoverIdx = rawIdx;
    this.draw();

    if (this.tooltip) {
      const stepSec = this.series.window_sec <= 10 ? 0.25 : 1;
      const agoSec = Math.max(0, age * stepSec);
      const agoLabel = agoSec === 0 ? 'Live' : `${agoSec.toFixed(agoSec % 1 === 0 ? 0 : 2)}s ago`;
      const rows = [`<div class="chart-tooltip-head">${escapeHtml(this.series.mac)} &bull; ${agoLabel}</div>`];

      for (const curve of this.series.curves) {
        const offset = refLen - curve.points.length;
        const idx = rawIdx - offset;
        const pt = idx >= 0 && idx < curve.points.length ? curve.points[idx] : null;
        const color = SERIES_COLORS[curve.color_index % SERIES_COLORS.length];
        const valStr = pt && pt.rssi !== null ? `${pt.rssi} dBm` : '--';
        rows.push(
          `<div class="chart-tooltip-row"><span style="color:${color}">${escapeHtml(curve.gateway_key)}</span><strong class="mono-num">${valStr}</strong></div>`,
        );
      }

      this.tooltip.innerHTML = rows.join('');
      const posX = mouseX + 14 + 175 > rect.width ? Math.max(8, mouseX - 184) : mouseX + 14;
      this.tooltip.style.left = `${Math.round(posX)}px`;
      this.tooltip.hidden = false;
    }
  }
}

function mapDbmY(dbm: number, plotH: number): number {
  const clamped = Math.max(RSSI_MIN_DBM, Math.min(RSSI_MAX_DBM, dbm));
  const norm = (clamped - RSSI_MIN_DBM) / (RSSI_MAX_DBM - RSSI_MIN_DBM);
  return PAD_T + plotH - norm * plotH;
}

function maxCurveLength(curves: ScannerCurve[]): number {
  let m = 0;
  for (const c of curves) {
    if (c.points.length > m) m = c.points.length;
  }
  return m;
}

function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (ch) => {
    if (ch === '&') return '&amp;';
    if (ch === '<') return '&lt;';
    if (ch === '>') return '&gt;';
    if (ch === '"') return '&quot;';
    return '&#39;';
  });
}
