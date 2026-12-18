import type { PerfPoint } from './ws_viewport';

export interface SplinePoint {
  x: number;
  y: number;
}

export function traceMonotoneSpline(ctx: CanvasRenderingContext2D, pts: SplinePoint[]): void {
  const n = pts.length;
  if (n === 0) return;
  ctx.moveTo(pts[0].x, pts[0].y);
  if (n === 1) return;
  if (n === 2) {
    ctx.lineTo(pts[1].x, pts[1].y);
    return;
  }

  const dx: number[] = new Array(n - 1);
  const slopes: number[] = new Array(n - 1);
  for (let i = 0; i < n - 1; i++) {
    const deltaX = pts[i + 1].x - pts[i].x;
    dx[i] = Math.abs(deltaX) < 0.001 ? 0.001 : deltaX;
    slopes[i] = (pts[i + 1].y - pts[i].y) / dx[i];
  }

  const tangents: number[] = new Array(n);
  tangents[0] = slopes[0];
  tangents[n - 1] = slopes[n - 2];

  for (let i = 1; i < n - 1; i++) {
    const s0 = slopes[i - 1];
    const s1 = slopes[i];
    if (s0 * s1 <= 0) {
      tangents[i] = 0;
    } else {
      const w1 = 2 * dx[i] + dx[i - 1];
      const w2 = dx[i] + 2 * dx[i - 1];
      tangents[i] = (w1 + w2) / (w1 / s0 + w2 / s1);
    }
  }

  for (let i = 0; i < n - 1; i++) {
    if (Math.abs(slopes[i]) < 1e-6) {
      tangents[i] = 0;
      tangents[i + 1] = 0;
    } else {
      const a = tangents[i] / slopes[i];
      const b = tangents[i + 1] / slopes[i];
      const norm = a * a + b * b;
      if (norm > 9) {
        const tau = 3 / Math.sqrt(norm);
        tangents[i] = tau * a * slopes[i];
        tangents[i + 1] = tau * b * slopes[i];
      }
    }
  }

  for (let i = 0; i < n - 1; i++) {
    const third = dx[i] / 3;
    const cp1x = pts[i].x + third;
    const cp1y = pts[i].y + third * tangents[i];
    const cp2x = pts[i + 1].x - third;
    const cp2y = pts[i + 1].y - third * tangents[i + 1];
    ctx.bezierCurveTo(cp1x, cp1y, cp2x, cp2y, pts[i + 1].x, pts[i + 1].y);
  }
}

export class PerfChartCanvas {
  private readonly canvas: HTMLCanvasElement;
  private readonly tooltip: HTMLElement | null;
  private points: PerfPoint[] = [];
  private scheduled = false;
  private hoverIdx = -1;

  constructor(canvas: HTMLCanvasElement, initial: PerfPoint[], tooltip: HTMLElement | null = null) {
    this.canvas = canvas;
    this.tooltip = tooltip;
    this.points = initial;
    this.bindEvents();
    this.requestDraw();
  }

  update(points: PerfPoint[]): void {
    this.points = points;
    this.requestDraw();
  }

  requestDraw(): void {
    if (this.scheduled) return;
    this.scheduled = true;
    window.requestAnimationFrame(() => {
      this.scheduled = false;
      this.draw();
    });
  }

  private bindEvents(): void {
    window.addEventListener('resize', () => this.requestDraw());
    this.canvas.addEventListener('mousemove', (ev) => this.handleHover(ev.clientX));
    this.canvas.addEventListener('mouseleave', () => {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.requestDraw();
    });
  }

  private draw(): void {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = this.canvas.clientWidth;
    const height = 220;
    if (width < 40) return;

    this.canvas.width = Math.floor(width * dpr);
    this.canvas.height = Math.floor(height * dpr);
    const ctx = this.canvas.getContext('2d');
    if (!ctx) return;

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const style = getComputedStyle(document.documentElement);
    const isLight = document.documentElement.dataset.theme === 'light';
    const muted = style.getPropertyValue('--text-muted').trim() || '#64748B';
    const border = style.getPropertyValue('--border-hairline').trim() || 'rgba(148,163,184,0.16)';
    const accent = style.getPropertyValue('--accent').trim() || '#0EA5E9';
    const good = style.getPropertyValue('--good').trim() || '#10B981';
    const bad = style.getPropertyValue('--bad').trim() || '#F43F5E';
    const crosshairCol = isLight ? 'rgba(15, 23, 42, 0.32)' : 'rgba(255, 255, 255, 0.36)';
    const dotStroke = isLight ? '#ffffff' : '#0f172a';

    const padL = 44;
    const padR = 14;
    const padT = 16;
    const padB = 24;
    const cw = width - padL - padR;
    const ch = height - padT - padB;
    if (cw <= 0 || ch <= 0) return;

    let maxVal = 50;
    for (const p of this.points) {
      if (p.total_pps > maxVal) maxVal = p.total_pps;
      if (p.accepted_pps > maxVal) maxVal = p.accepted_pps;
    }
    maxVal = Math.ceil(maxVal * 1.15);

    ctx.font = '11px ui-monospace, monospace';
    ctx.fillStyle = muted;
    ctx.strokeStyle = border;
    ctx.lineWidth = 1;
    ctx.textAlign = 'right';
    ctx.textBaseline = 'middle';

    for (let i = 0; i <= 4; i++) {
      const y = padT + (ch * i) / 4;
      const val = Math.round(maxVal * (1 - i / 4));
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(width - padR, y);
      ctx.stroke();
      ctx.fillText(String(val), padL - 7, y);
    }

    for (let i = 0; i <= 6; i++) {
      const x = padL + (cw * i) / 6;
      ctx.beginPath();
      ctx.moveTo(x, padT);
      ctx.lineTo(x, padT + ch);
      ctx.stroke();
      if (i % 2 === 0) {
        const label = i === 6 ? 'Now' : `-${(6 - i) * 10}s`;
        ctx.textAlign = i === 0 ? 'left' : i === 6 ? 'right' : 'center';
        ctx.fillText(label, x, padT + ch + 14);
      }
    }

    if (this.points.length < 2) {
      ctx.textAlign = 'center';
      ctx.fillText('Waiting for 1s telemetry buckets...', padL + cw / 2, padT + ch / 2);
      return;
    }

    this.drawLine(ctx, padL, padT, cw, ch, maxVal, accent, 'rgba(14, 165, 233, 0.14)', (p) => p.total_pps);
    this.drawLine(ctx, padL, padT, cw, ch, maxVal, good, 'rgba(16, 185, 129, 0.10)', (p) => p.accepted_pps);
    this.drawLine(ctx, padL, padT, cw, ch, maxVal, bad, 'rgba(244, 63, 94, 0.10)', (p) => p.dropped_pps);

    const totalPoints = 60;
    const n = Math.min(this.points.length, totalPoints);
    if (this.hoverIdx >= 0 && this.hoverIdx < n) {
      const stepX = cw / (totalPoints - 1);
      const startIdx = totalPoints - n;
      const hx = padL + (startIdx + this.hoverIdx) * stepX;
      const pt = this.points[this.points.length - n + this.hoverIdx];

      ctx.beginPath();
      ctx.setLineDash([3, 3]);
      ctx.strokeStyle = crosshairCol;
      ctx.lineWidth = 1;
      ctx.moveTo(hx, padT);
      ctx.lineTo(hx, padT + ch);
      ctx.stroke();
      ctx.setLineDash([]);

      for (const [val, color] of [
        [pt.total_pps, accent],
        [pt.accepted_pps, good],
        [pt.dropped_pps, bad],
      ] as Array<[number, string]>) {
        const hy = padT + ch - (Math.min(val, maxVal) / maxVal) * ch;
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

  private handleHover(clientX: number): void {
    const totalPoints = 60;
    const n = Math.min(this.points.length, totalPoints);
    if (n < 2) return;

    const rect = this.canvas.getBoundingClientRect();
    const padL = 44;
    const padR = 14;
    const cw = rect.width - padL - padR;
    const mouseX = clientX - rect.left;
    if (cw <= 0 || mouseX < padL || mouseX > padL + cw) {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.requestDraw();
      return;
    }

    const stepX = cw / (totalPoints - 1);
    const startIdx = totalPoints - n;
    const slotFromLeft = Math.round((mouseX - padL) / stepX);
    const idx = slotFromLeft - startIdx;
    if (idx < 0 || idx >= n) {
      this.hoverIdx = -1;
      if (this.tooltip) this.tooltip.hidden = true;
      this.requestDraw();
      return;
    }

    this.hoverIdx = idx;
    this.requestDraw();

    if (this.tooltip) {
      const slice = this.points.slice(this.points.length - n);
      const pt = slice[idx];
      const age = n - 1 - idx;
      const agoLabel = age === 0 ? 'Now' : `${age}s ago`;
      const accPct = pt.total_pps > 0 ? `${((pt.accepted_pps * 100) / pt.total_pps).toFixed(1)}%` : '--';
      this.tooltip.innerHTML = [
        `<div class="chart-tooltip-head">${agoLabel}</div>`,
        `<div class="chart-tooltip-row"><span style="color:#0EA5E9">Total</span><strong class="mono-num">${pt.total_pps} pps</strong></div>`,
        `<div class="chart-tooltip-row"><span style="color:#10B981">Accepted</span><strong class="mono-num">${pt.accepted_pps} pps (${accPct})</strong></div>`,
        `<div class="chart-tooltip-row"><span style="color:#F43F5E">Dropped</span><strong class="mono-num">${pt.dropped_pps} pps</strong></div>`,
        `<div class="chart-tooltip-row"><span>Active</span><strong class="mono-num">${pt.unique_macs}</strong></div>`,
      ].join('');
      const posX = mouseX + 14 + 185 > rect.width ? Math.max(8, mouseX - 194) : mouseX + 14;
      this.tooltip.style.left = `${Math.round(posX)}px`;
      this.tooltip.hidden = false;
    }
  }

  private drawLine(
    ctx: CanvasRenderingContext2D,
    padL: number,
    padT: number,
    cw: number,
    ch: number,
    maxVal: number,
    color: string,
    fillTint: string,
    pick: (p: PerfPoint) => number,
  ): void {
    const totalPoints = 60;
    const n = Math.min(this.points.length, totalPoints);
    const slice = this.points.slice(this.points.length - n);
    const stepX = cw / (totalPoints - 1);
    const startIdx = totalPoints - n;

    const pts: SplinePoint[] = new Array(n);
    for (let i = 0; i < n; i++) {
      pts[i] = {
        x: padL + (startIdx + i) * stepX,
        y: padT + ch - (Math.min(pick(slice[i]), maxVal) / maxVal) * ch,
      };
    }

    const grad = ctx.createLinearGradient(0, padT, 0, padT + ch);
    grad.addColorStop(0, fillTint);
    grad.addColorStop(1, 'rgba(0, 0, 0, 0)');

    ctx.beginPath();
    traceMonotoneSpline(ctx, pts);
    ctx.lineTo(pts[n - 1].x, padT + ch);
    ctx.lineTo(pts[0].x, padT + ch);
    ctx.closePath();
    ctx.fillStyle = grad;
    ctx.fill();

    ctx.beginPath();
    traceMonotoneSpline(ctx, pts);
    ctx.strokeStyle = color;
    ctx.lineWidth = 2;
    ctx.stroke();
  }
}
