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
  private points: PerfPoint[] = [];
  private scheduled = false;

  constructor(canvas: HTMLCanvasElement, initial: PerfPoint[]) {
    this.canvas = canvas;
    this.points = initial;
    this.requestDraw();
    window.addEventListener('resize', () => this.requestDraw());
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
    const muted = style.getPropertyValue('--text-muted').trim() || '#64748B';
    const border = style.getPropertyValue('--border-hairline').trim() || 'rgba(148,163,184,0.16)';
    const accent = style.getPropertyValue('--accent').trim() || '#0EA5E9';
    const good = style.getPropertyValue('--good').trim() || '#10B981';
    const bad = style.getPropertyValue('--bad').trim() || '#F43F5E';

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
    }

    if (this.points.length < 2) {
      ctx.textAlign = 'center';
      ctx.fillText('Waiting for 1s telemetry buckets...', padL + cw / 2, padT + ch / 2);
      return;
    }

    this.drawLine(ctx, padL, padT, cw, ch, maxVal, accent, 'rgba(14, 165, 233, 0.14)', (p) => p.total_pps);
    this.drawLine(ctx, padL, padT, cw, ch, maxVal, good, 'rgba(16, 185, 129, 0.10)', (p) => p.accepted_pps);
    this.drawLine(ctx, padL, padT, cw, ch, maxVal, bad, 'rgba(244, 63, 94, 0.10)', (p) => p.dropped_pps);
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
