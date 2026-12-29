// 3D view of the detector assembly. Same camera, shader helpers and painted board faces as the board
// preview (view3d.js, cad3d.js); the bodies are the meshes the server ran its check on.
//
// Adds groups that can be hidden or made see-through, an exploded view, a section plane, picking with
// snapping to corners, red for colliding bodies and hatching for representative ones. World frame:
// the assembly frame of the server in mm. A shown point is `true point + explode * step`.

import { compileProgram, mat4LookAt, mat4Multiply, mat4Perspective } from "../cad3d.js";
import { EDA_THEME } from "./doc.js";
import { Board3D, FOV, programNames, rgb } from "./view3d.js";

const RAD = Math.PI / 180;
const C = EDA_THEME.asm;
const NO_CLIP = [0, 0, 0, 1];
const FIT_MARGIN_PX = 14;
const SEE_THROUGH = 0.35; // below this a body is picked only when nothing solid is behind it

export const GROUPS = ["crystal", "coupling", "sipm", "board", "parts", "enclosure"];
const GROUP_OF = { crystal: "crystal", coupling: "coupling", sipm: "sipm", pcb_board: "board", pcb_part: "parts" };

const VERT = `
  attribute vec3 aPosition;
  attribute vec3 aNormal;
  uniform mat4 uMVP;
  varying vec3 vNormal;
  varying vec3 vPos;
  void main() {
    gl_Position = uMVP * vec4(aPosition, 1.0);
    vNormal = aNormal;
    vPos = aPosition;
  }
`;
const FRAG = `
  #ifdef GL_FRAGMENT_PRECISION_HIGH
  precision highp float;
  #else
  precision mediump float;
  #endif
  varying vec3 vNormal;
  varying vec3 vPos;
  uniform vec4 uClip;
  uniform vec4 uColor;
  uniform float uHatch; // stripe period in pixels, 0 = none
  uniform float uPlain; // 1 = no light (edges)
  void main() {
    if (dot(uClip.xyz, vPos) > uClip.w) discard;
    vec3 c = uColor.rgb;
    float inside = gl_FrontFacing ? 0.0 : 1.0;
    if (uPlain < 0.5) {
      vec3 n = normalize(vNormal);
      float shade = 0.36 + 0.5 * abs(dot(n, vec3(0.35, -0.45, 0.82))) + 0.2 * max(0.0, dot(n, vec3(-0.5, 0.4, -0.77)));
      // The inside of a solid shows only where it is cut: one flat tone reads as the cut face
      c = mix(c * shade, c * 0.62, inside);
      if (uHatch > 0.0 && mod(gl_FragCoord.x + gl_FragCoord.y, uHatch) < 0.28 * uHatch) c = mix(c, vec3(1.0), 0.3);
    }
    gl_FragColor = vec4(c, uColor.a);
  }
`;

const add = (a, b, s = 1) => [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s];
const sub = (a, b) => add(a, b, -1);
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const shift = (o) => new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, o[0], o[1], o[2], 1]);

/** Triangles with flat normals, visible edges (two faces at an angle), corners and bounds. */
function drawable(body) {
  const { positions_mm: p, indices } = body;
  const at = (i) => [p[3 * i], p[3 * i + 1], p[3 * i + 2]];
  const verts = Array.from({ length: p.length / 3 }, (_, i) => at(i));
  const fill = [];
  const tris = [];
  const edges = new Map();
  for (let k = 0; k < indices.length; k += 3) {
    const ids = [indices[k], indices[k + 1], indices[k + 2]];
    const [a, b, c] = ids.map((i) => verts[i]);
    let n = cross(sub(b, a), sub(c, a));
    const l = Math.hypot(...n) || 1;
    n = n.map((v) => v / l);
    for (const q of [a, b, c]) fill.push(...q, ...n);
    tris.push([a, b, c]);
    ids.forEach((i, m) => {
      const j = ids[(m + 1) % 3];
      const key = i < j ? `${i},${j}` : `${j},${i}`;
      const seen = edges.get(key);
      if (seen) seen.push(n);
      else edges.set(key, [verts[i], verts[j], n]);
    });
  }
  const lines = [];
  for (const [a, b, n1, n2] of edges.values()) {
    if (!n2 || dot(n1, n2) < 0.8) lines.push(...a, ...n1, ...b, ...n1);
  }
  const box = [0, 1, 2].map((k) => verts.reduce((m, v) => [Math.min(m[0], v[k]), Math.max(m[1], v[k])], [Infinity, -Infinity]));
  return { verts, tris, fill, lines, lo: box.map((b) => b[0]), hi: box.map((b) => b[1]) };
}

export class Assembly3D extends Board3D {
  constructor(canvas, onChange) {
    super(canvas, onChange);
    this.groups = Object.fromEntries(GROUPS.map((g) => [g, { show: true, alpha: 1 }]));
    this.groups.enclosure.alpha = 0.25;
    this.groups.coupling.alpha = 0.7;
    this.footerPx = 0; // covered by the note at the bottom of the view
    this.step = 0; // exploded view: mm per unit of `explode`
    this.section = { on: false, axis: 0, pos: 0, flip: false };
    this.bodies = [];
    this.colliding = new Set();
    this.matrix = null; // board -> assembly
    this.geometry = null;
  }

  _init() {
    super._init();
    if (!this.gl) return;
    const prog = compileProgram(this.gl, VERT, FRAG);
    if (!prog) {
      this.gl = null;
      return;
    }
    this.bodyProg = programNames(this.gl, prog, ["aPosition", "aNormal"], ["uMVP", "uClip", "uColor", "uHatch", "uPlain"]);
    this.geometry = null; // buffers of a lost context are gone
    this.bodies = [];
  }

  /** `geometry` is the one of the server answer; `rep(group)` tells whether its sizes are only illustrative. */
  setScene(doc, sides, look, geometry, rep) {
    if (!this.ready) return;
    const [xs, ys] = [doc.outlinePoly.map((p) => p[0]), doc.outlinePoly.map((p) => p[1])];
    this.scene = {
      x0: Math.min(...xs), y0: Math.min(...ys), x1: Math.max(...xs), y1: Math.max(...ys),
      thick: Number(doc.raw.board?.thickness_mm) || 1.6, outline: doc.outlinePoly,
    };
    const gl = this.gl;
    if (geometry !== this.geometry) {
      for (const b of this.bodies) for (const s of [b.gpu?.fill, b.gpu?.lines]) if (s) gl.deleteBuffer(s.buf);
      const upload = (data) => {
        const buf = gl.createBuffer();
        gl.bindBuffer(gl.ARRAY_BUFFER, buf);
        gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW);
        return { buf, count: data.length / 6 };
      };
      this.geometry = geometry;
      this.matrix = geometry.board_matrix;
      this.bodies = geometry.bodies.map((b) => {
        const { fill, lines, ...shape } = drawable(b);
        return {
          id: b.id, group: GROUP_OF[b.category] || "enclosure", estimated: b.is_representative, explode: b.explode, ...shape,
          gpu: { fill: upload(fill), lines: upload(lines) },
        };
      });
    }
    for (const b of this.bodies) b.rep = b.estimated || Boolean(rep(b.group));
    this.setLook(sides, look);
  }

  offset(body) {
    return body.explode.map((v) => v * this.step);
  }

  offsetOf(id) {
    const b = this.bodies.find((q) => q.id === id);
    return b ? this.offset(b) : [0, 0, 0];
  }

  get mapShown() {
    return Boolean(this.gpu?.faces.some((f) => f.flat));
  }

  alphaOf(body) {
    const g = this.groups[body.group];
    if (!g.show) return 0;
    // Red has to be seen, but a wall must not cover the part it collides with
    if (this.colliding.has(body.id)) return Math.max(g.alpha, body.group === "enclosure" ? 0.4 : 0.85);
    // A colour map must not hide under the things that stand on the board
    return this.mapShown && body.group !== "board" ? Math.min(g.alpha, 0.3) : g.alpha;
  }

  /** Box of what is shown, moved apart as shown; of everything when all is hidden. */
  bounds() {
    const shown = this.bodies.filter((b) => this.alphaOf(b) > 0);
    const [lo, hi] = [[Infinity, Infinity, Infinity], [-Infinity, -Infinity, -Infinity]];
    for (const b of shown.length ? shown : this.bodies) {
      const o = this.offset(b);
      for (let k = 0; k < 3; k++) {
        lo[k] = Math.min(lo[k], b.lo[k] + o[k]);
        hi[k] = Math.max(hi[k], b.hi[k] + o[k]);
      }
    }
    return { lo, hi };
  }

  _span() {
    const { lo, hi } = this.bounds();
    return Math.hypot(...sub(hi, lo)) || 1;
  }

  fit(view) {
    if (!this.bodies.length) return;
    const { lo, hi } = this.bounds();
    this.cam.target = add(lo, sub(hi, lo), 0.5);
    this.cam.dist = this._span() / Math.sin(0.5 * FOV);
    if (view === "free") Object.assign(this.cam, { yaw: -58 * RAD, pitch: 26 * RAD });
    else {
      const sign = view === "bottom" ? -1 : 1;
      const n = (this.matrix ? this.matrix.slice(8, 11) : [0, 0, 1]).map((v) => v * sign);
      const flat = Math.hypot(n[0], n[1]) < 1e-3;
      this.cam.yaw = flat ? -90 * Math.sign(n[2]) * RAD : Math.atan2(n[1], n[0]);
      this.cam.pitch = clamp(Math.asin(clamp(n[2], -1, 1)), -89.9 * RAD, 89.9 * RAD);
    }
    // Close in on the drawn box until it fills the free part of the canvas
    const [w, h] = [Math.max(1, this.canvas.clientWidth - 2 * FIT_MARGIN_PX), Math.max(1, this.canvas.clientHeight - 2 * FIT_MARGIN_PX - this.footerPx)];
    const corners = Array.from({ length: 8 }, (_, i) => lo.map((v, k) => ((i >> k) & 1 ? hi[k] : v)));
    for (let turn = 0; turn < 8; turn++) {
      const q = corners.map((p) => this.project(p));
      if (q.includes(null)) break;
      const [x0, x1, y0, y1] = [0, 1].flatMap((k) => [Math.min(...q.map((p) => p[k])), Math.max(...q.map((p) => p[k]))]);
      const mm = (2 * this.cam.dist * Math.tan(0.5 * FOV)) / Math.max(1, this.canvas.clientHeight); // per pixel at the target
      const { right, up } = this._basis();
      const [dx, dy] = [0.5 * (x0 + x1 - this.canvas.clientWidth), 0.5 * (y0 + y1 - this.canvas.clientHeight + this.footerPx)];
      this.cam.target = add(add(this.cam.target, right, dx * mm), up, -dy * mm);
      this.cam.dist *= Math.max((x1 - x0) / w, (y1 - y0) / h);
    }
  }

  zoom(factor) {
    if (!this.bodies.length) return;
    const span = this._span();
    this.cam.dist = clamp(this.cam.dist / factor, Math.max(2, 0.03 * span), 8 * span);
  }

  /** Bring a point of the assembly into the middle, close enough to see it. */
  focus(point, id) {
    this.cam.target = add(point, this.offsetOf(id));
    this.cam.dist = Math.min(this.cam.dist, clamp(0.55 * this._span(), 12, 60));
  }

  viewSide() {
    const { back } = this._basis();
    return dot(back, this.matrix ? this.matrix.slice(8, 11) : [0, 0, 1]) < 0 ? "bottom" : "top";
  }

  _boardOffset() {
    const board = this.bodies.find((b) => b.group === "board");
    return board ? this.offset(board) : [0, 0, 0];
  }

  /** Point or direction from the shown assembly into board coordinates. */
  _toBoard(p, isPoint) {
    const m = this.matrix;
    const q = isPoint ? sub(sub(p, m.slice(12, 15)), this._boardOffset()) : p;
    return [0, 4, 8].map((c) => dot(m.slice(c, c + 3), q));
  }

  facePoint(px, py) {
    if (!this.matrix) return null;
    const { eye, dir } = this._ray(px, py);
    return super.facePoint(px, py, { eye: this._toBoard(eye, true), dir: this._toBoard(dir, false) });
  }

  /** Section plane as `[nx, ny, nz, d]`: kept where n . p <= d. */
  clip(o = [0, 0, 0]) {
    if (!this.section.on) return NO_CLIP;
    const n = [0, 0, 0];
    n[this.section.axis] = this.section.flip ? -1 : 1;
    return [...n, n[this.section.axis] * this.section.pos - dot(n, o)];
  }

  /**
   * Nearest body under the pointer: `{ body, shown, point, snapped }`, with `point` in the assembly
   * without the exploded offset. A see-through body counts only when nothing solid is behind it.
   */
  hit(px, py, snapPx = 0) {
    if (!this.bodies.length) return null;
    const { eye, dir } = this._ray(px, py);
    const best = { solid: { t: Infinity }, thin: { t: Infinity } };
    for (const body of this.bodies) {
      const alpha = this.alphaOf(body);
      if (alpha <= 0) continue;
      const o = this.offset(body);
      const from = sub(eye, o);
      let [near, far] = [0, Infinity];
      for (let k = 0; k < 3; k++) {
        const [a, b] = [(body.lo[k] - from[k]) / dir[k], (body.hi[k] - from[k]) / dir[k]];
        near = Math.max(near, Math.min(a, b));
        far = Math.min(far, Math.max(a, b));
      }
      const slot = best[alpha < SEE_THROUGH ? "thin" : "solid"];
      if (near > far || near >= slot.t) continue;
      const clip = this.clip(o);
      for (const [a, b, c] of body.tris) {
        const [e1, e2] = [sub(b, a), sub(c, a)];
        const h = cross(dir, e2);
        const det = dot(e1, h);
        if (Math.abs(det) < 1e-12) continue;
        const s = sub(from, a);
        const u = dot(s, h) / det;
        if (u < 0 || u > 1) continue;
        const q = cross(s, e1);
        const v = dot(dir, q) / det;
        if (v < 0 || u + v > 1) continue;
        const t = dot(e2, q) / det;
        if (t <= 1e-6 || t >= slot.t) continue;
        const point = add(from, dir, t);
        if (dot(clip, point) <= clip[3]) Object.assign(slot, { t, body, point });
      }
    }
    const found = best.solid.body ? best.solid : best.thin;
    if (!found.body) return null;
    let { point } = found;
    let snapped = false;
    if (snapPx) {
      const o = this.offset(found.body);
      const clip = this.clip(o);
      let limit = snapPx;
      for (const v of found.body.verts) {
        if (dot(clip, v) > clip[3]) continue;
        const s = this.project(add(v, o));
        const d = s ? Math.hypot(s[0] - px, s[1] - py) : Infinity;
        if (d < limit) [limit, point, snapped] = [d, v, true];
      }
    }
    return { body: found.body, point, shown: add(point, this.offset(found.body)), snapped };
  }

  /** Shown point to CSS pixels of the canvas, or null behind the camera. */
  project(p) {
    const { back, right, up, eye } = this._basis();
    const d = sub(p, eye);
    const depth = -dot(d, back);
    if (depth <= 1e-6) return null;
    const f = (0.5 * this.canvas.clientHeight) / Math.tan(0.5 * FOV) / depth;
    return [0.5 * this.canvas.clientWidth + dot(d, right) * f, 0.5 * this.canvas.clientHeight - dot(d, up) * f];
  }

  render() {
    const gl = this.gl;
    if (!gl || !this.scene || !this.bodies.length) return false;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const [w, h] = [Math.max(1, Math.round(this.canvas.clientWidth * dpr)), Math.max(1, Math.round(this.canvas.clientHeight * dpr))];
    if (this.canvas.width !== w || this.canvas.height !== h) [this.canvas.width, this.canvas.height] = [w, h];
    const { eye, back } = this._basis();
    const { dist, target } = this.cam;
    const proj = mat4Perspective(FOV, w / h, Math.max(0.05, 0.02 * dist), dist + 4 * this._span() + 50);
    const mvp = mat4Multiply(proj, mat4LookAt(eye, target, [0, 0, 1]));

    gl.viewport(0, 0, w, h);
    gl.clearColor(...rgb(C.background), 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);
    gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    const m = this.bodyProg;
    const draw = (set, mode, color, { hatch = 0, plain = 0 } = {}) => {
      gl.uniform4fv(m.uColor, color);
      gl.uniform1f(m.uHatch, hatch);
      gl.uniform1f(m.uPlain, plain);
      gl.bindBuffer(gl.ARRAY_BUFFER, set.buf);
      gl.vertexAttribPointer(m.aPosition, 3, gl.FLOAT, false, 24, 0);
      gl.vertexAttribPointer(m.aNormal, 3, gl.FLOAT, false, 24, 12);
      gl.drawArrays(mode, 0, set.count);
    };
    const paint = (body, alpha) => {
      const o = this.offset(body);
      const local = mat4Multiply(mvp, shift(o));
      const clip = this.clip(o);
      const red = this.colliding.has(body.id);
      const tone = rgb(red ? C.collision : C[body.group]);
      const solid = alpha > 0.995;
      const look = { hatch: body.rep ? 11 * dpr : 0 };
      gl.useProgram(m.prog);
      gl.uniformMatrix4fv(m.uMVP, false, local);
      gl.uniform4fv(m.uClip, clip);
      gl.enableVertexAttribArray(m.aPosition);
      gl.enableVertexAttribArray(m.aNormal);
      gl.enable(gl.POLYGON_OFFSET_FILL);
      // The painted faces lie in the plane of the board mesh: it steps back by more than the rounding
      gl.polygonOffset(1, body.group === "board" ? 32 : 1);
      if (!solid) { // depth first, so only the nearest surface is blended
        gl.colorMask(false, false, false, false);
        draw(body.gpu.fill, gl.TRIANGLES, [0, 0, 0, 1]);
        gl.colorMask(true, true, true, true);
        gl.enable(gl.BLEND);
      }
      draw(body.gpu.fill, gl.TRIANGLES, [...tone, alpha], look);
      gl.disable(gl.POLYGON_OFFSET_FILL);
      gl.enable(gl.BLEND);
      const edge = red ? rgb(C.collisionEdge) : solid ? tone.map((v) => 0.3 * v) : rgb(C.edge);
      draw(body.gpu.lines, gl.LINES, [...edge, solid ? 1 : Math.max(0.35, alpha)], { plain: 1 });
      gl.disableVertexAttribArray(m.aPosition);
      gl.disableVertexAttribArray(m.aNormal);
      if (body.group === "board" && this.matrix && !red) {
        const n = this._toBoard(clip.slice(0, 3), false);
        const d = clip[3] - dot(clip, this.matrix.slice(12, 15));
        this._drawFaces(mat4Multiply(local, new Float32Array(this.matrix)), this._toBoard(eye, true), this.section.on ? [...n, d] : NO_CLIP, alpha);
      }
      gl.disable(gl.BLEND);
    };
    const depth = (b) => dot(add(add(b.lo, sub(b.hi, b.lo), 0.5), this.offset(b)), back);
    const shown = this.bodies.map((b) => [b, this.alphaOf(b)]).filter(([, a]) => a > 0);
    for (const [b, a] of shown) if (a > 0.995) paint(b, 1);
    for (const [b, a] of shown.filter(([, q]) => q <= 0.995).sort((p, q) => depth(p[0]) - depth(q[0]))) paint(b, a);
    gl.depthFunc(gl.LESS);
    return true;
  }
}
