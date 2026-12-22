import { traceMonotoneSpline, type SplinePoint } from './canvas_perf';
import type { ProximityCurve, ProximitySeriesPayload } from './ws_viewport';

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

const RSSI_MIN_DBM = -100;
const RSSI_MAX_DBM = -10;
const PAD_L = 44;
const PAD_R = 14;
const PAD_T = 14;
const WINNER_BAR_H = 8;
const WINNER_GAP = 6;
const PAD_B = 38;

export class ProximityChartCanvas {
  private readonly canvas: HTMLCanvasElement;
  private readonly strip: HTMLElement | null;
  private readonly tooltip: HTMLElement | null;
  private readonly tableWrap: HTMLElement | null;
  private readonly emptyText: string;
  private readonly nodeLabel: string;
  private readonly nodeColLabel: string;
  private series: ProximitySeriesPayload | null = null;
  private hoverIdx = -1;
  private rafId = 0;

  constructor(
    canvas: HTMLCanvasElement,
    strip: HTMLElement | null,
    tooltip: HTMLElement | null,
    tableWrap: HTMLElement | null = null,
    emptyText = 'Waiting for 1s sliding-window samples',
    nodeLabel = 'Nearest',
    nodeColLabel = 'Reader ID',
  ) {
    this.canvas = canvas;
    this.strip = strip;
    this.tooltip = tooltip;
    this.tableWrap = tableWrap;
    this.emptyText = emptyText;
    this.nodeLabel = nodeLabel;
    this.nodeColLabel = nodeColLabel;
    this.bindEvents();
    this.requestDraw();
  }

  update(payload: ProximitySeriesPayload | null | undefined): void {
    this.series = payload ?? null;
    if (!this.series || this.series.curves.length === 0) {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
    }
    this.renderMetaStrip();
    this.renderNodesTable();
    this.requestDraw();
  }

  requestDraw(): void {
    if (this.rafId !== 0) return;
    this.rafId = window.requestAnimationFrame(() => {
      this.rafId = 0;
      this.draw();
    });
  }

  private bindEvents(): void {
    window.addEventListener('resize', () => this.draw());
    this.canvas.addEventListener('mousemove', (ev) => this.handleHover(ev.clientX));
    this.canvas.addEventListener('mouseleave', () => {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.draw();
    });
  }

  private renderMetaStrip(): void {
    if (!this.strip) return;
    const s = this.series;
    if (!s || s.curves.length === 0 || !s.current_winner) {
      this.strip.textContent = this.emptyText;
      return;
    }

    const parts: string[] = [];
    const winCol = SERIES_COLORS[(s.winner_color_index ?? 0) % SERIES_COLORS.length];
    const winScore = s.winner_score !== null ? `${s.winner_score.toFixed(1)} dBm` : '-';
    parts.push(
      `<span class="prox-winner-chip"><i class="lg-dot" style="background:${winCol}"></i><span>${escapeHtml(this.nodeLabel)}</span><strong class="mono-num">${escapeHtml(s.current_winner)}</strong><span class="mono-num">${winScore}</span></span>`,
    );
    if (s.runner_up_delta !== null) {
      const sign = s.runner_up_delta >= 0 ? '+' : '';
      parts.push(
        `<span class="mono-num dim-text">${sign}${s.runner_up_delta.toFixed(1)} dB</span>`,
      );
    }
    parts.push(
      `<span class="mono-num dim-text">${s.switches_60s} ${s.switches_60s === 1 ? 'switch' : 'switches'}</span>`,
    );
    for (const c of s.curves) {
      const col = SERIES_COLORS[c.color_index % SERIES_COLORS.length];
      const sc = c.last_score !== null ? `${c.last_score.toFixed(1)} dBm` : '-';
      parts.push(
        `<span class="legend-item"><i class="lg-dot" style="background:${col}"></i><strong class="mono-num">${escapeHtml(c.node_id)}</strong><span class="mono-num">${sc}</span><span class="mono-num dim-text">${c.window_packets}p</span></span>`,
      );
    }
    this.strip.innerHTML = parts.join('');
  }

  private renderNodesTable(): void {
    if (!this.tableWrap) return;
    const nodes = this.series?.nodes ?? [];
    if (nodes.length === 0) {
      this.tableWrap.hidden = true;
      this.tableWrap.innerHTML = '';
      return;
    }
    this.tableWrap.hidden = false;
    const rows = nodes.map((n) => {
      const dot =
        n.color_index !== null
          ? `<i class="lg-dot" style="background:${SERIES_COLORS[n.color_index % SERIES_COLORS.length]}"></i>`
          : '<i class="lg-dot lg-dot-muted"></i>';
      const score = n.last_score !== null ? `${n.last_score.toFixed(1)} dBm` : '-';
      const delta =
        n.delta_vs_winner === null
          ? '-'
          : n.is_winner
            ? '0.0 dB'
            : `${n.delta_vs_winner > 0 ? '+' : ''}${n.delta_vs_winner.toFixed(1)} dB`;
      const rowCls = n.is_winner ? ' class="is-winner"' : '';
      return `<tr${rowCls}><td class="mono-num">${n.rank}</td><td><span class="legend-item">${dot}<strong class="mono-num">${escapeHtml(n.node_id)}</strong></span></td><td class="mono-num num-col">${score}</td><td class="mono-num num-col">${delta}</td><td class="mono-num num-col">${n.window_packets}</td><td class="mono-num num-col">${n.win_secs_60s}s</td></tr>`;
    });
    this.tableWrap.innerHTML = `<table class="prox-table"><thead><tr><th>#</th><th>${escapeHtml(this.nodeColLabel)}</th><th class="num-col">Score</th><th class="num-col">Delta</th><th class="num-col">Packets</th><th class="num-col">Win (60s)</th></tr></thead><tbody>${rows.join('')}</tbody></table>`;
  }

  private draw(): void {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = this.canvas.clientWidth;
    const height = 210;
    if (width < 40) return;

    if (
      this.canvas.width !== Math.floor(width * dpr) ||
      this.canvas.height !== Math.floor(height * dpr)
    ) {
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
    const barBg = isLight ? 'rgba(15, 23, 42, 0.06)' : 'rgba(255, 255, 255, 0.06)';

    const plotW = width - PAD_L - PAD_R;
    const plotH = height - PAD_T - PAD_B;
    if (plotW <= 0 || plotH <= 0) {
      ctx.restore();
      return;
    }

    const barY = PAD_T + plotH + WINNER_GAP;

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

    const xLabels = ['-60s', '-45s', '-30s', '-15s', 'Now'];
    ctx.textBaseline = 'middle';
    for (let i = 0; i <= 4; i++) {
      const x = PAD_L + (plotW * i) / 4;
      ctx.beginPath();
      ctx.moveTo(x, PAD_T);
      ctx.lineTo(x, PAD_T + plotH);
      ctx.stroke();
      ctx.textAlign = i === 0 ? 'left' : i === 4 ? 'right' : 'center';
      ctx.fillText(xLabels[i], x, barY + WINNER_BAR_H + 13);
    }

    ctx.fillStyle = barBg;
    ctx.fillRect(PAD_L, barY, plotW, WINNER_BAR_H);

    const s = this.series;
    if (!s || s.curves.length === 0 || s.winners.length === 0) {
      ctx.textAlign = 'center';
      ctx.fillStyle = muted;
      ctx.fillText(this.emptyText, PAD_L + plotW / 2, PAD_T + plotH / 2);
      ctx.restore();
      return;
    }

    const visibleSlots = s.visible_slots || 60;
    const refLen = s.winners.length;
    const stepX = plotW / Math.max(1, visibleSlots - 1);

    for (let i = 0; i < refLen; i++) {
      const w = s.winners[i];
      const age = refLen - 1 - i;
      const slotIdx = visibleSlots - 1 - age;
      if (slotIdx < 0) continue;
      const xLeft = Math.max(PAD_L, PAD_L + slotIdx * stepX - stepX / 2);
      const xRight = Math.min(PAD_L + plotW, PAD_L + slotIdx * stepX + stepX / 2);
      if (w.color_index !== null && xRight > xLeft) {
        ctx.fillStyle = SERIES_COLORS[w.color_index % SERIES_COLORS.length];
        ctx.fillRect(xLeft, barY, xRight - xLeft + 0.5, WINNER_BAR_H);
      }
      if (w.switched) {
        const sx = PAD_L + slotIdx * stepX;
        ctx.save();
        ctx.beginPath();
        ctx.setLineDash([2, 3]);
        ctx.strokeStyle = isLight ? 'rgba(15, 23, 42, 0.35)' : 'rgba(255, 255, 255, 0.45)';
        ctx.lineWidth = 1;
        ctx.moveTo(sx, PAD_T);
        ctx.lineTo(sx, barY + WINNER_BAR_H);
        ctx.stroke();
        ctx.restore();
      }
    }

    ctx.save();
    ctx.beginPath();
    ctx.rect(PAD_L, PAD_T - 4, plotW, plotH + 8);
    ctx.clip();
    for (const curve of s.curves) {
      this.drawCurve(ctx, curve, visibleSlots, stepX, plotH);
    }
    ctx.restore();

    if (this.hoverIdx >= 0 && this.hoverIdx < refLen) {
      const age = refLen - 1 - this.hoverIdx;
      const hx = PAD_L + (visibleSlots - 1 - age) * stepX;
      if (hx >= PAD_L && hx <= PAD_L + plotW) {
        ctx.save();
        ctx.beginPath();
        ctx.setLineDash([3, 3]);
        ctx.strokeStyle = crosshairCol;
        ctx.lineWidth = 1;
        ctx.moveTo(hx, PAD_T);
        ctx.lineTo(hx, barY + WINNER_BAR_H);
        ctx.stroke();
        ctx.restore();

        for (const curve of s.curves) {
          const pt = curve.points[this.hoverIdx];
          if (!pt || pt.score === null) continue;
          const hy = mapDbmY(pt.score, plotH);
          const col = SERIES_COLORS[curve.color_index % SERIES_COLORS.length];
          ctx.beginPath();
          ctx.arc(hx, hy, 3.8, 0, Math.PI * 2);
          ctx.fillStyle = col;
          ctx.fill();
          ctx.lineWidth = 1.5;
          ctx.strokeStyle = dotStroke;
          ctx.stroke();
        }
      }
    }

    ctx.restore();
  }

  private drawCurve(
    ctx: CanvasRenderingContext2D,
    curve: ProximityCurve,
    visibleSlots: number,
    stepX: number,
    plotH: number,
  ): void {
    const n = curve.points.length;
    if (n === 0) return;

    const color = SERIES_COLORS[curve.color_index % SERIES_COLORS.length];
    const segments: SplinePoint[][] = [];
    let current: SplinePoint[] = [];

    for (let i = 0; i < n; i++) {
      const pt = curve.points[i];
      if (pt.score === null) {
        if (current.length > 0) {
          segments.push(current);
          current = [];
        }
        continue;
      }
      const age = n - 1 - i;
      const x = PAD_L + (visibleSlots - 1 - age) * stepX;
      const y = mapDbmY(pt.score, plotH);
      current.push({ x, y });
    }
    if (current.length > 0) segments.push(current);

    ctx.save();
    ctx.strokeStyle = color;
    ctx.lineWidth = 2;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    for (const seg of segments) {
      if (seg.length === 1) {
        ctx.beginPath();
        ctx.arc(seg[0].x, seg[0].y, 2.5, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.fill();
      } else {
        ctx.beginPath();
        traceMonotoneSpline(ctx, seg);
        ctx.stroke();
      }
    }

    const lastSeg = segments[segments.length - 1];
    if (lastSeg && lastSeg.length > 0) {
      const end = lastSeg[lastSeg.length - 1];
      ctx.beginPath();
      ctx.arc(end.x, end.y, 3, 0, Math.PI * 2);
      ctx.fillStyle = color;
      ctx.fill();
    }
    ctx.restore();
  }

  private handleHover(clientX: number): void {
    const s = this.series;
    if (!s || s.winners.length === 0 || !this.tooltip) return;

    const rect = this.canvas.getBoundingClientRect();
    const plotW = rect.width - PAD_L - PAD_R;
    if (plotW <= 0) return;

    const visibleSlots = s.visible_slots || 60;
    const refLen = s.winners.length;
    const stepX = plotW / Math.max(1, visibleSlots - 1);
    const localX = clientX - rect.left;
    const slotFloat = (localX - PAD_L) / stepX;
    const slotIdx = Math.round(slotFloat);
    const age = visibleSlots - 1 - slotIdx;
    const idx = refLen - 1 - age;

    if (idx < 0 || idx >= refLen || localX < PAD_L || localX > PAD_L + plotW) {
      this.hoverIdx = -1;
      this.tooltip.hidden = true;
      this.draw();
      return;
    }

    this.hoverIdx = idx;
    const w = s.winners[idx];
    const d = new Date(w.ts_ms);
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    const ss = String(d.getSeconds()).padStart(2, '0');
    const timeLabel = `${hh}:${mm}:${ss} (-${age}s)`;

    const rows: string[] = [];
    rows.push(`<div class="chart-tooltip-head mono-num">${timeLabel}</div>`);
    if (w.winner) {
      const col = SERIES_COLORS[(w.color_index ?? 0) % SERIES_COLORS.length];
      const sw = w.switched ? ' [SWITCH]' : '';
      rows.push(
        `<div class="chart-tooltip-row"><span class="legend-item"><i class="lg-dot" style="background:${col}"></i>${escapeHtml(this.nodeLabel)}</span><strong class="mono-num">${escapeHtml(w.winner)}${sw}</strong></div>`,
      );
    }
    for (const c of s.curves) {
      const pt = c.points[idx];
      if (!pt || pt.score === null) continue;
      const col = SERIES_COLORS[c.color_index % SERIES_COLORS.length];
      rows.push(
        `<div class="chart-tooltip-row"><span class="legend-item"><i class="lg-dot" style="background:${col}"></i>${escapeHtml(c.node_id)}</span><span class="mono-num">${pt.score.toFixed(1)} dBm (${pt.packets}p)</span></div>`,
      );
    }

    this.tooltip.innerHTML = rows.join('');
    this.tooltip.hidden = false;
    const tipX = Math.min(rect.width - 196, Math.max(8, localX + 12));
    this.tooltip.style.left = `${tipX}px`;
    this.tooltip.style.top = '10px';
    this.draw();
  }
}

function mapDbmY(dbm: number, plotH: number): number {
  const clamped = Math.max(RSSI_MIN_DBM, Math.min(RSSI_MAX_DBM, dbm));
  const ratio = (RSSI_MAX_DBM - clamped) / (RSSI_MAX_DBM - RSSI_MIN_DBM);
  return PAD_T + ratio * plotH;
}

function escapeHtml(raw: string): string {
  return raw
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

