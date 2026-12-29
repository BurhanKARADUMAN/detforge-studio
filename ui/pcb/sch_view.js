// Canvas view of the schematic sheet: camera, drawing and hit test. What is shown comes from the
// controller (sch.js) through `scene()`; nothing here changes the document.

import { EDA_THEME } from "./doc.js";
import {
  bodyBox, distToSegment, pinPoint, resolveNets, sheetBox, symbolsBox, toSheet,
} from "./sch_model.js";

const T = EDA_THEME.sch;
const FONT = "ui-monospace, Consolas, monospace";
const TEXT_MM = 1.7;
const GLYPHS = ["Resistor", "Capacitor", "Inductor", "Diode"];

const twoPin = (sym) => GLYPHS.includes(sym.kind) && sym.pins?.length === 2
  && sym.pins[0].y === sym.pins[1].y && Math.abs(sym.pins[0].x - sym.pins[1].x) > 7;

export class SchView {
  constructor(canvas, scene) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.scene = scene;
    this.cam = { cx: 60, cy: 45, s: 6 };
    this.w = 0;
    this.h = 0;
  }

  /** True when the canvas has a size; a first size fits the drawing. */
  resize() {
    const r = this.canvas.getBoundingClientRect();
    if (r.width < 40 || r.height < 40) return false;
    const first = !this.w;
    this.dpr = Math.min(window.devicePixelRatio || 1, 2);
    const old = this.rect;
    this.rect = r;
    [this.w, this.h] = [r.width, r.height];
    this.canvas.width = Math.round(r.width * this.dpr);
    this.canvas.height = Math.round(r.height * this.dpr);
    if (this.hold && !first) {
      // The inspector or the hint line can resize the canvas in the middle of a drag: the sheet stays under the pointer.
      this.cam.cx += (r.left - old.left + (r.width - old.width) / 2) / this.cam.s;
      this.cam.cy += (r.top - old.top + (r.height - old.height) / 2) / this.cam.s;
    } else if (first || this.fitted) this.fit();
    this.render();
    return true;
  }

  toWorld(sx, sy) {
    return [this.cam.cx + (sx - this.w / 2) / this.cam.s, this.cam.cy + (sy - this.h / 2) / this.cam.s];
  }

  toScreen(x, y) {
    return [(x - this.cam.cx) * this.cam.s + this.w / 2, (y - this.cam.cy) * this.cam.s + this.h / 2];
  }

  fit() {
    const b = sheetBox(this.scene().sch) || [0, 0, 120, 80];
    // Room for the net names that stand outside the last pins
    const [w, h] = [b[2] - b[0] + 26, b[3] - b[1] + 12];
    this.cam = {
      cx: (b[0] + b[2]) / 2, cy: (b[1] + b[3]) / 2, s: Math.max(1, Math.min(14, this.w / w, this.h / h)),
    };
    this.fitted = true;
    this.render();
  }

  zoom(factor, sx = this.w / 2, sy = this.h / 2) {
    const [x, y] = this.toWorld(sx, sy);
    this.cam.s = Math.max(1, Math.min(80, this.cam.s * factor));
    this.cam.cx = x - (sx - this.w / 2) / this.cam.s;
    this.cam.cy = y - (sy - this.h / 2) / this.cam.s;
    this.fitted = false;
    this.render();
  }

  pan(dx, dy) {
    this.cam.cx -= dx / this.cam.s;
    this.cam.cy -= dy / this.cam.s;
    this.fitted = false;
    this.render();
  }

  /** Bring a symbol into view when it is not. */
  reveal(sym) {
    if (!sym || !this.w) return;
    const [x0, y0, x1, y1] = symbolsBox(sym);
    const [a, b] = [this.toScreen(x0, y0), this.toScreen(x1, y1)];
    if (a[0] < 0 || a[1] < 0 || b[0] > this.w || b[1] > this.h) {
      this.cam.cx = (x0 + x1) / 2;
      this.cam.cy = (y0 + y1) / 2;
      this.fitted = false;
    }
    this.render();
  }

  _labelBox(l) {
    this.ctx.font = `600 ${TEXT_MM * 10}px ${FONT}`;
    const w = this.ctx.measureText(l.text).width / 10;
    if (l.power !== undefined) {
      const up = l.power !== "gnd";
      const half = Math.max(1.3, w / 2);
      return [l.x - half, l.y - (up ? 3.8 : 0), l.x + half, l.y + (up ? 0 : 4.6)];
    }
    const d = ((l.rot || 0) % 360 + 360) % 360;
    if (d === 90) return [l.x - TEXT_MM - 0.4, l.y - w - 0.3, l.x, l.y];
    if (d === 270) return [l.x - TEXT_MM - 0.4, l.y, l.x, l.y + w + 0.3];
    return d === 180 ? [l.x - w - 0.3, l.y - TEXT_MM - 0.4, l.x, l.y] : [l.x, l.y - TEXT_MM - 0.4, l.x + w + 0.3, l.y];
  }

  /** Item under a sheet point: `{ type, id, net, pin }`. Pins and labels go before wires and bodies. */
  hit([x, y]) {
    const { sch, nets } = this.scene();
    const tol = Math.max(0.4, 6 / this.cam.s);
    const inBox = (b, m = 0) => x >= b[0] - m && x <= b[2] + m && y >= b[1] - m && y <= b[3] + m;
    for (let si = sch.symbols.length - 1; si >= 0; si--) {
      const s = sch.symbols[si];
      for (let pi = 0; pi < (s.pins || []).length; pi++) {
        const p = pinPoint(s, s.pins[pi]);
        if (Math.hypot(p[0] - x, p[1] - y) <= Math.min(tol, 1)) {
          return { type: "symbol", id: s.id, net: nets.pins[si][pi], pin: s.pins[pi].num };
        }
      }
    }
    for (let i = sch.labels.length - 1; i >= 0; i--) {
      if (inBox(this._labelBox(sch.labels[i]))) return { type: "label", id: sch.labels[i].id, net: nets.labels[i] };
    }
    for (let i = sch.wires.length - 1; i >= 0; i--) {
      const w = sch.wires[i];
      if (distToSegment([x, y], w.a, w.b) <= tol) return { type: "wire", id: w.id, net: nets.wires[i] };
    }
    const s = sch.symbols.findLast((q) => inBox(symbolsBox(q)));
    return s ? { type: "symbol", id: s.id, net: "" } : null;
  }

  /** Ids of all items that lie completely inside a rectangle of the sheet. */
  inside(a, b) {
    const { sch } = this.scene();
    const r = [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[0], b[0]), Math.max(a[1], b[1])];
    const has = (q) => q[0] >= r[0] && q[1] >= r[1] && q[2] <= r[2] && q[3] <= r[3];
    return [
      ...sch.symbols.filter((s) => has(symbolsBox(s))),
      ...sch.wires.filter((w) => has([Math.min(w.a[0], w.b[0]), Math.min(w.a[1], w.b[1]), Math.max(w.a[0], w.b[0]), Math.max(w.a[1], w.b[1])])),
      ...sch.labels.filter((l) => has([l.x, l.y, l.x, l.y])),
    ].map((it) => it.id);
  }

  render() {
    if (this._raf) return;
    this._raf = requestAnimationFrame(() => {
      this._raf = 0;
      this._draw();
    });
  }

  _draw() {
    if (!this.w) return;
    const { sch, nets, selected, net, ghost, path, box } = this.scene();
    const { ctx, cam, dpr } = this;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = EDA_THEME.bg;
    ctx.fillRect(0, 0, this.w, this.h);
    this._grid();
    ctx.setTransform(dpr * cam.s, 0, 0, dpr * cam.s, dpr * (this.w / 2 - cam.cx * cam.s), dpr * (this.h / 2 - cam.cy * cam.s));
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    this._items(sch, nets, selected, net);
    if (ghost) {
      ctx.globalAlpha = 0.75;
      this._items(ghost, resolveNets(ghost), null, null);
      ctx.globalAlpha = 1;
    }
    if (path) {
      ctx.strokeStyle = T.highlight;
      ctx.lineWidth = Math.max(0.2, 1.4 / cam.s);
      ctx.beginPath();
      path.forEach((p, i) => (i ? ctx.lineTo(...p) : ctx.moveTo(...p)));
      ctx.stroke();
    }
    if (box) {
      ctx.strokeStyle = T.frame;
      ctx.lineWidth = 1 / cam.s;
      ctx.strokeRect(box[0][0], box[0][1], box[1][0] - box[0][0], box[1][1] - box[0][1]);
    }
  }

  _grid() {
    const { ctx, cam } = this;
    const step = 2.54 * (cam.s < 3 ? 5 : 1);
    const [x0, y0] = this.toWorld(0, 0);
    const [x1, y1] = this.toWorld(this.w, this.h);
    ctx.fillStyle = EDA_THEME.gridMajor;
    for (let x = Math.ceil(x0 / step) * step; x <= x1; x += step) {
      for (let y = Math.ceil(y0 / step) * step; y <= y1; y += step) {
        const [sx, sy] = this.toScreen(x, y);
        ctx.fillRect(Math.round(sx), Math.round(sy), 1.2, 1.2);
      }
    }
  }

  _items(sch, nets, selected, net) {
    const { ctx, cam } = this;
    const thin = Math.max(0.15, 1 / cam.s);
    const isNet = (n) => Boolean(net) && n === net;
    sch.wires.forEach((w, i) => {
      const on = isNet(nets.wires[i]) || selected?.has(w.id);
      ctx.strokeStyle = on ? T.highlight : T.wire;
      ctx.lineWidth = on ? thin * 2.2 : thin * 1.3;
      ctx.beginPath();
      ctx.moveTo(...w.a);
      ctx.lineTo(...w.b);
      ctx.stroke();
    });
    ctx.fillStyle = T.wire;
    for (const d of nets.dots) {
      ctx.beginPath();
      ctx.arc(d[0], d[1], 0.45, 0, 2 * Math.PI);
      ctx.fill();
    }
    sch.symbols.forEach((s, si) => this._symbol(s, nets.pins[si], selected?.has(s.id), isNet, thin));
    sch.labels.forEach((l, i) => this._label(l, isNet(nets.labels[i]) || selected?.has(l.id), thin));
  }

  _symbol(s, pinNets, isSelected, isNet, thin) {
    const { ctx, cam } = this;
    const [x0, y0, x1, y1] = bodyBox(s);
    const at = (x, y) => toSheet(s, x, y);
    const draw = (pts, close = false) => {
      ctx.beginPath();
      pts.forEach(([x, y], i) => (i ? ctx.lineTo(...at(x, y)) : ctx.moveTo(...at(x, y))));
      if (close) ctx.closePath();
    };
    const glyph = twoPin(s);
    const ink = isSelected ? T.highlight : T.outline;
    // Pins from the connection point to the body
    let [lead0, lead1] = [x0, x1];
    if (glyph && s.kind === "Capacitor") [lead0, lead1] = [-0.5, 0.5];
    if (glyph && s.kind === "Diode") [lead0, lead1] = [-1.3, 1.3];
    (s.pins || []).forEach((p, i) => {
      const inX = p.x <= x0 ? lead0 : p.x >= x1 ? lead1 : p.x;
      const inY = p.y < y0 ? y0 : p.y > y1 ? y1 : p.y;
      const on = isNet(pinNets[i]);
      ctx.strokeStyle = on ? T.highlight : T.pin;
      ctx.lineWidth = on ? thin * 2.2 : thin;
      draw([[p.x, p.y], [inX, inY]]);
      ctx.stroke();
      if (!pinNets[i]) {
        ctx.strokeStyle = T.open;
        ctx.lineWidth = thin;
        ctx.beginPath();
        ctx.arc(...at(p.x, p.y), 0.4, 0, 2 * Math.PI);
        ctx.stroke();
      }
    });
    ctx.strokeStyle = ink;
    ctx.fillStyle = T.body;
    ctx.lineWidth = thin * (isSelected ? 2 : 1.4);
    if (glyph && s.kind === "Capacitor") {
      for (const x of [-0.5, 0.5]) {
        draw([[x, -1.6], [x, 1.6]]);
        ctx.stroke();
      }
    } else if (glyph && s.kind === "Diode") {
      // Pin A, or pin 2 when the pins are only numbered, is the anode (KiCad: pin 1 is the cathode)
      const left = s.pins[0].x < s.pins[1].x ? s.pins[0] : s.pins[1];
      const right = left === s.pins[0] ? s.pins[1] : s.pins[0];
      const isAnode = (p) => /^a/i.test(p.name || "") || /^a/i.test(p.num);
      const d = isAnode(left) || (!isAnode(right) && left.num === "2") ? 1 : -1;
      draw([[-1.3 * d, -1.3], [-1.3 * d, 1.3], [1.3 * d, 0]], true);
      ctx.fill();
      ctx.stroke();
      draw([[1.3 * d, -1.3], [1.3 * d, 1.3]]);
      ctx.stroke();
    } else if (glyph && s.kind === "Inductor") {
      const pts = [];
      for (let k = 0; k <= 48; k++) {
        const u = k / 12;
        pts.push([-2.54 + 1.27 * (Math.floor(Math.min(u, 3.999)) + (1 - Math.cos(Math.PI * (u - Math.floor(Math.min(u, 3.999))))) / 2),
          -0.9 * Math.sin(Math.PI * (u - Math.floor(Math.min(u, 3.999))))]);
      }
      draw(pts);
      ctx.stroke();
    } else {
      draw([[x0, y0], [x1, y0], [x1, y1], [x0, y1]], true);
      ctx.fill();
      ctx.stroke();
    }

    // Texts always read from the left, also on turned symbols
    const text = (str, x, y, mm, color, align, base) => {
      if (!str || mm * cam.s < 6) return;
      ctx.font = `600 ${mm}px ${FONT}`;
      ctx.fillStyle = color;
      ctx.textAlign = align;
      ctx.textBaseline = base;
      ctx.fillText(str, x, y);
    };
    const onSide = Math.abs(((Number(s.rot) || 0) % 180) - 0) < 1e-6;
    const outer = [at(x0, y0), at(x1, y1)];
    const box = [0, 1].map((i) => Math.min(outer[0][i], outer[1][i])).concat([0, 1].map((i) => Math.max(outer[0][i], outer[1][i])));
    if (glyph) {
      // Capacitor plates and the diode reach further out than the body box
      const k = onSide ? 1 : 0;
      const mid = (box[k] + box[k + 2]) / 2;
      box[k] = Math.min(box[k], mid - 1.6);
      box[k + 2] = Math.max(box[k + 2], mid + 1.6);
    }
    const refInk = isSelected ? T.highlight : T.refdes;
    if (onSide) {
      const mid = (box[0] + box[2]) / 2;
      text(s.refdes, mid, box[1] - 0.7, TEXT_MM, refInk, "center", "alphabetic");
      text(s.value, mid, box[3] + 0.6, TEXT_MM * 0.9, T.value, "center", "top");
    } else {
      const mid = (box[1] + box[3]) / 2;
      text(s.refdes, box[2] + 0.7, mid - 0.3, TEXT_MM, refInk, "left", "alphabetic");
      text(s.value, box[2] + 0.7, mid + 0.4, TEXT_MM * 0.9, T.value, "left", "top");
    }
    if (glyph) return;
    for (const p of s.pins || []) {
      const [px, py] = at(p.x, p.y);
      const inner = at(p.x <= x0 ? x0 + 0.5 : p.x >= x1 ? x1 - 0.5 : p.x, p.y < y0 ? y0 + 0.5 : p.y > y1 ? y1 - 0.5 : p.y);
      const flat = Math.abs(inner[1] - py) < 0.01;
      const right = inner[0] < px;
      if (flat) {
        text(p.num, (px + (right ? box[2] : box[0])) / 2, py - 0.25, 1.15, T.pinText, "center", "alphabetic");
        // Names only where they fit beside the name across the body; the number is on the pin anyway
        const across = s.pins.find((q) => q !== p && Math.abs(at(q.x, q.y)[1] - py) < 1.2 && (at(q.x, q.y)[0] < px) === right);
        const wide = (q) => (q?.name && q.name !== q.num ? q.name.length * 0.72 : 0);
        if (wide(p) && wide(p) + wide(across) + 1.05 <= box[2] - box[0]) {
          text(p.name, inner[0], py, 1.2, T.pinText, right ? "right" : "left", "middle");
        }
      } else {
        text(p.num, px + 0.3, (py + inner[1]) / 2, 1.15, T.pinText, "left", "middle");
      }
    }
  }

  _label(l, on, thin) {
    const { ctx, cam } = this;
    const power = l.power !== undefined;
    ctx.fillStyle = on ? T.highlight : power ? T.power : T.label;
    ctx.strokeStyle = ctx.fillStyle;
    ctx.lineWidth = thin * 1.4;
    const show = TEXT_MM * cam.s >= 6;
    ctx.font = `600 ${TEXT_MM}px ${FONT}`;
    if (power) {
      const d = l.power === "gnd" ? 1 : -1;
      ctx.beginPath();
      ctx.moveTo(l.x, l.y);
      ctx.lineTo(l.x, l.y + 1.27 * d);
      const bars = d > 0 ? [[1.27, 1.2], [1.75, 0.75], [2.23, 0.3]] : [[-1.27, 1.2]];
      for (const [y, half] of bars) {
        ctx.moveTo(l.x - half, l.y + y);
        ctx.lineTo(l.x + half, l.y + y);
      }
      ctx.stroke();
      ctx.textAlign = "center";
      ctx.textBaseline = d > 0 ? "top" : "alphabetic";
      if (show) ctx.fillText(l.text, l.x, l.y + (d > 0 ? 2.7 : -1.8));
      return;
    }
    ctx.fillRect(l.x - 0.25, l.y - 0.25, 0.5, 0.5);
    if (!show) return;
    const d = ((l.rot || 0) % 360 + 360) % 360;
    ctx.save();
    ctx.translate(l.x, l.y);
    if (d === 90 || d === 270) ctx.rotate(-Math.PI / 2);
    ctx.textAlign = d === 180 || d === 270 ? "right" : "left";
    ctx.textBaseline = "alphabetic";
    ctx.fillText(l.text, ctx.textAlign === "right" ? -0.3 : 0.3, -0.5);
    ctx.restore();
  }
}
