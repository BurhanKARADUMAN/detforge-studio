// Interactive 3D board preview on plain WebGL1, with the matrix and shader helpers of ui/cad3d.js.
//
// World frame: board millimetres, z up, bottom face at z = 0. Each board face is one textured quad
// painted by realistic.js; its transparent pixels (holes, outside of the outline) are cut away and
// hole and edge walls are real geometry. Part bodies are either a downloaded OBJ model or a block
// GENERATED from the footprint: its plan size comes from the F.Fab outline (else the courtyard), its
// height is not part of a footprint and is only representative. Callers must label it that way.
// part_bodies.js gives the block its shape; boards with very many parts keep the plain block.

import { compileProgram, mat4LookAt, mat4Multiply, mat4Perspective } from "../cad3d.js";
import { localToWorld, pointInPolygon } from "./doc.js";
import { addPartBody, metal } from "./part_bodies.js";
import { FINISHES, LAMINATE, boardHoles, paintSide } from "./realistic.js";

const RAD = Math.PI / 180;
export const FOV = 40 * RAD;
const MAX_TRIANGLES = 600000;
const EASYEDA_UNIT_MM = 0.254;
const IDENTITY = new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
const DETAIL_PARTS = 300; // more parts than this are drawn as plain blocks
const PLASTIC = [0.2, 0.21, 0.24];
const METAL = [0.8, 0.82, 0.84];
const MARK = [0.75, 0.77, 0.8];

const PRECISION = `
  #ifdef GL_FRAGMENT_PRECISION_HIGH
  precision highp float;
  #else
  precision mediump float;
  #endif
`;

// Lighting of a small photo studio: a large soft light from above, a strip behind and a dim room.
// `up` is 1 for things seen from above and -1 below the board, so the bottom side is lit as well.
const STUDIO = `
  vec3 studio(vec3 d, float rough, float up) {
    d.z *= up;
    vec3 room = mix(vec3(0.05, 0.055, 0.07), vec3(0.34, 0.38, 0.45), smoothstep(-0.35, 1.0, d.z));
    float k = mix(42.0, 2.5, sqrt(rough));
    float gain = mix(2.3, 0.62, sqrt(rough));
    float key = exp(k * (dot(d, normalize(vec3(-0.42, -0.38, 0.82))) - 1.0));
    float strip = exp(k * 0.5 * (dot(normalize(d * vec3(0.35, 1.0, 1.0)), normalize(vec3(0.0, 0.74, 0.62))) - 1.0));
    float side = exp(k * 0.7 * (dot(d, normalize(vec3(0.86, -0.3, 0.4))) - 1.0));
    return room + gain * (vec3(1.0, 0.98, 0.95) * key + 0.55 * vec3(0.8, 0.9, 1.0) * strip + 0.4 * vec3(1.0, 0.92, 0.82) * side);
  }
`;

const BODY_VERT = `
  attribute vec3 aPosition;
  attribute vec3 aNormal;
  attribute vec4 aColor;
  uniform mat4 uMVP;
  uniform mat4 uModel;
  varying vec3 vNormal;
  varying vec3 vPos;
  varying vec4 vColor;
  void main() {
    gl_Position = uMVP * vec4(aPosition, 1.0);
    vPos = (uModel * vec4(aPosition, 1.0)).xyz;
    vNormal = mat3(uModel[0].xyz, uModel[1].xyz, uModel[2].xyz) * aNormal;
    vColor = aColor;
  }
`;
const BODY_FRAG = `${PRECISION}
  varying vec3 vNormal;
  varying vec3 vPos;
  varying vec4 vColor; // alpha: surface code of part_bodies.js
  uniform vec3 uEye;
  ${STUDIO}
  void main() {
    vec3 v = normalize(uEye - vPos);
    vec3 n = normalize(vNormal);
    if (dot(n, v) < 0.0) n = -n;
    float up = uEye.z < 0.0 ? -1.0 : 1.0;
    vec3 d = reflect(-v, n);
    float edge = pow(1.0 - max(dot(n, v), 0.0), 5.0);
    vec3 c;
    if (vColor.a < 0.49) {
      float rough = vColor.a / 0.48;
      c = mix(vColor.rgb, vec3(1.0), 0.6 * edge) * studio(d, rough, up) * 0.95;
    } else {
      float rough = vColor.a > 0.985 ? 0.9 : (vColor.a - 0.5) / 0.48;
      vec3 light = studio(n, 1.0, up) * 0.98;
      c = vColor.rgb * light + (0.04 + 0.7 * edge * (1.0 - rough)) * studio(d, rough, up);
    }
    gl_FragColor = vec4(c / (0.82 + 0.3 * c), 1.0);
  }
`;

const FACE_VERT = `
  attribute vec3 aPosition;
  attribute vec2 aUv;
  uniform mat4 uMVP;
  varying vec2 vUv;
  varying vec3 vPos;
  void main() {
    gl_Position = uMVP * vec4(aPosition, 1.0);
    vUv = aUv;
    vPos = aPosition;
  }
`;
const FACE_FRAG = `${PRECISION}
  varying vec2 vUv;
  varying vec3 vPos;
  uniform sampler2D uTex;
  uniform vec3 uEye;
  uniform vec2 uTexel;
  uniform vec3 uFinish; // color of the exposed copper
  uniform float uSide;
  uniform float uFlat;
  uniform float uAlpha;
  uniform vec4 uClip; // section plane: kept where dot(xyz, position) <= w
  ${STUDIO}
  float height(vec2 at) { return dot(texture2D(uTex, at).rgb, vec3(0.35, 0.45, 0.2)); }
  void main() {
    if (dot(uClip.xyz, vPos) > uClip.w) discard;
    vec4 t = texture2D(uTex, vUv);
    if (t.a < 0.5) discard;
    if (uFlat > 0.5) { gl_FragColor = vec4(t.rgb, uAlpha); return; } // colours of a map mean values
    vec3 v = normalize(uEye - vPos);
    // Copper and print stand out of the laminate by a few hundredths of a millimetre
    vec2 e = 1.5 * uTexel;
    vec2 slope = vec2(height(vUv - vec2(e.x, 0.0)) - height(vUv + vec2(e.x, 0.0)), height(vUv - vec2(0.0, e.y)) - height(vUv + vec2(0.0, e.y)));
    vec3 n = normalize(vec3(clamp(slope, -0.4, 0.4) * 0.9, uSide));
    vec3 d = reflect(-v, n);
    float bare = 1.0 - smoothstep(0.05, 0.16, distance(t.rgb, uFinish));
    float edge = pow(1.0 - max(dot(n, v), 0.0), 5.0);
    vec3 mask = t.rgb * (0.78 + 0.22 * studio(n, 1.0, uSide)) + (0.045 + 0.55 * edge) * studio(d, 0.22, uSide);
    vec3 pad = t.rgb * (0.8 + 0.32 * studio(d, 0.45, uSide));
    gl_FragColor = vec4(mix(mask, pad, bare), uAlpha);
  }
`;

export const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

/** Triangle list with flat normals and one color per triangle. */
class Mesh {
  constructor() {
    this.pos = [];
    this.norm = [];
    this.col = [];
  }

  tri(a, b, c, color) {
    const u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    const v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    const l = Math.hypot(...n) || 1;
    for (const p of [a, b, c]) {
      this.pos.push(p[0], p[1], p[2]);
      this.norm.push(n[0] / l, n[1] / l, n[2] / l);
      this.col.push(color[0], color[1], color[2], color[3] ?? 1);
    }
  }

  /**
   * Skin over rings with the same number of points. `smooth` rounds the normals over the edges, `cap`
   * closes the last ring. The shader turns every normal to the viewer, so the winding does not matter.
   */
  loft(rings, color, { smooth = false, cap = false } = {}) {
    const n = rings[0].length;
    const seen = new Map();
    for (let i = 0; i + 1 < rings.length; i++) {
      for (let k = 0; k < n; k++) {
        const q = (k + 1) % n;
        const start = this.norm.length;
        this.quad(rings[i][k], rings[i][q], rings[i + 1][q], rings[i + 1][k], color);
        if (!smooth) continue;
        [[i, k], [i, q], [i + 1, q], [i, k], [i + 1, q], [i + 1, k]].forEach(([a, b], s) => {
          const at = start + 3 * s;
          const id = a * n + b;
          const sum = seen.get(id) || seen.set(id, { sum: [0, 0, 0], at: [] }).get(id);
          for (let c = 0; c < 3; c++) sum.sum[c] += this.norm[at + c];
          sum.at.push(at);
        });
      }
    }
    for (const { sum, at } of seen.values()) {
      const l = Math.hypot(...sum) || 1;
      for (const s of at) for (let c = 0; c < 3; c++) this.norm[s + c] = sum[c] / l;
    }
    if (cap) {
      const top = rings[rings.length - 1];
      for (let k = 1; k < n - 1; k++) this.tri(top[0], top[k], top[k + 1], color);
    }
  }

  /** Flat round mark; `at` maps local to world. */
  disc(x, y, z, r, color, at) {
    const top = ringOf(x, y, r, 20).map(([u, v]) => at(u, v, z));
    for (let i = 1; i < top.length - 1; i++) this.tri(top[0], top[i], top[i + 1], color);
  }

  quad(a, b, c, d, color) {
    this.tri(a, b, c, color);
    this.tri(a, c, d, color);
  }

  /** Upright wall along a closed ring of points. */
  wall(ring, z0, z1, color) {
    ring.forEach(([x, y], i) => {
      const [u, v] = ring[(i + 1) % ring.length];
      if (x !== u || y !== v) this.quad([x, y, z0], [u, v, z0], [u, v, z1], [x, y, z1], color);
    });
  }

  /** Block over [x0, y0, x1, y1]; the top is drawn in by `inset`. `at` maps local to world. */
  block([x0, y0, x1, y1], z0, z1, color, at, inset = 0) {
    const low = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map((p) => at(p[0], p[1], z0));
    const i = inset;
    const high = [[x0 + i, y0 + i], [x1 - i, y0 + i], [x1 - i, y1 - i], [x0 + i, y1 - i]].map((p) => at(p[0], p[1], z1));
    this.quad(...low, color);
    this.quad(...high, color);
    for (let k = 0; k < 4; k++) this.quad(low[k], low[(k + 1) % 4], high[(k + 1) % 4], high[k], color);
  }
}

const ringOf = (x, y, r, n) => Array.from({ length: n }, (_, i) => {
  const a = (i / n) * 2 * Math.PI;
  return [x + r * Math.cos(a), y + r * Math.sin(a)];
});

const newBox = () => [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
const grow = (box, p) => {
  for (let k = 0; k < 3; k++) {
    if (p[k] < box[k]) box[k] = p[k];
    if (p[k] > box[k + 3]) box[k + 3] = p[k];
  }
};

/**
 * Plan size of a part body in footprint coordinates: `{ box, from }` with `from` "fab" or
 * "courtyard", or null when the footprint has neither. Nothing is made up in that case.
 */
export function bodyOutline(fp) {
  const b = newBox();
  for (const g of fp?.graphics || []) {
    if (!/\.Fab$/.test(g.layer || "")) continue;
    if (g.kind === "circle" && g.center) {
      grow(b, [g.center[0] - g.radius, g.center[1] - g.radius, 0]);
      grow(b, [g.center[0] + g.radius, g.center[1] + g.radius, 0]);
    } else {
      for (const p of [g.a, g.b, ...(g.poly || [])]) if (p) grow(b, [p[0], p[1], 0]);
    }
  }
  if (b[3] - b[0] > 0.1 && b[4] - b[1] > 0.1) return { box: [b[0], b[1], b[3], b[4]], from: "fab" };
  const c = fp?.courtyard;
  if (c && c.max_x - c.min_x > 0.1 && c.max_y - c.min_y > 0.1) {
    return { box: [c.min_x, c.min_y, c.max_x, c.max_y], from: "courtyard" };
  }
  return null;
}

const outlineRing = ([x0, y0, x1, y1]) => [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];

/** Representative height of a generated body; a footprint does not state one. */
export const bodyHeight = ([x0, y0, x1, y1]) => clamp(0.4 * Math.min(x1 - x0, y1 - y0), 0.3, 4);

/** Bounds of a pad in footprint coordinates, with its own rotation. */
function padBox(p) {
  const a = (Number(p.rot) || 0) * RAD;
  const [c, s] = [Math.abs(Math.cos(a)), Math.abs(Math.sin(a))];
  const [w, h] = [Number(p.w) || 0, Number(p.h) || 0];
  const [hx, hy] = [0.5 * (w * c + h * s), 0.5 * (w * s + h * c)];
  return [p.x - hx, p.y - hy, p.x + hx, p.y + hy];
}

/** Plain body for large boards: block, pin 1 mark, and metal where pads reach out of the block. */
function addBlock(mesh, fp, outline, at) {
  const [x0, y0, x1, y1] = outline.box;
  const h = bodyHeight(outline.box);
  const pads = fp.pads || [];
  const smd = pads.filter((p) => p.kind === "smd").map((p) => ({ ...p, box: padBox(p) }));
  mesh.block(outline.box, 0.03, h, PLASTIC, at, Math.min(0.1, 0.06 * Math.min(x1 - x0, y1 - y0)));

  if (outline.from === "fab" && pads.length === 2 && smd.length === 2) {
    const t = 0.012; // the end caps cover the block
    const alongX = Math.abs(smd[0].x - smd[1].x) >= Math.abs(smd[0].y - smd[1].y);
    const len = 0.2 * (alongX ? x1 - x0 : y1 - y0);
    const caps = alongX
      ? [[x0 - t, y0 - t, x0 + len, y1 + t], [x1 - len, y0 - t, x1 + t, y1 + t]]
      : [[x0 - t, y0 - t, x1 + t, y0 + len], [x0 - t, y1 - len, x1 + t, y1 + t]];
    for (const cap of caps) mesh.block(cap, 0.01, h + t, METAL, at);
  } else {
    for (const { box: b } of smd) {
      const out = [x0 - b[0], b[2] - x1, y0 - b[1], b[3] - y1];
      const k = out.indexOf(Math.max(...out));
      if (out[k] < 0.05) continue;
      const [hw, hh] = [0.15 * (b[2] - b[0]), 0.15 * (b[3] - b[1])];
      const lead = [
        [b[0] + hw, b[1] + hh, x0 + 0.05, b[3] - hh], [x1 - 0.05, b[1] + hh, b[2] - hw, b[3] - hh],
        [b[0] + hw, b[1] + hh, b[2] - hw, y0 + 0.05], [b[0] + hw, y1 - 0.05, b[2] - hw, b[3] - hh],
      ][k];
      mesh.block(lead, 0.01, Math.min(0.18, 0.5 * h), METAL, at);
    }
  }

  const one = pads.length > 2 && pads.find((p) => String(p.num) === "1");
  if (one) {
    const size = Math.min(x1 - x0, y1 - y0);
    const r = clamp(0.07 * size, 0.08, 0.5);
    const m = 2.6 * r;
    const ring = ringOf(clamp(one.x, x0 + m, x1 - m), clamp(one.y, y0 + m, y1 - m), r, 14);
    const top = ring.map(([x, y]) => at(x, y, h + 0.005));
    for (let i = 1; i < top.length - 1; i++) mesh.tri(top[0], top[i], top[i + 1], MARK);
  }
  return h;
}

/** OBJ text to triangles, with the diffuse colors of materials written inside the file. */
export function parseObj(text) {
  const verts = [];
  const pos = [];
  const col = [];
  const colors = new Map();
  let naming = "";
  let color = [0.55, 0.57, 0.6];
  for (const line of text.split("\n")) {
    const f = line.trim().split(/\s+/);
    if (f[0] === "v") {
      const p = [Number(f[1]), Number(f[2]), Number(f[3])];
      if (!p.every(Number.isFinite)) throw new Error("v");
      verts.push(p);
    } else if (f[0] === "newmtl") naming = f[1];
    else if (f[0] === "Kd") {
      const c = [Number(f[1]), Number(f[2]), Number(f[3])];
      if (c.every(Number.isFinite)) colors.set(naming, c);
    } else if (f[0] === "usemtl") color = colors.get(f[1]) || [0.55, 0.57, 0.6];
    else if (f[0] === "f") {
      const ids = f.slice(1).map((s) => {
        const i = parseInt(s, 10);
        return i < 0 ? verts.length + i : i - 1;
      });
      if (ids.some((i) => !verts[i])) throw new Error("f");
      for (let k = 2; k < ids.length; k++) {
        for (const i of [ids[0], ids[k - 1], ids[k]]) {
          pos.push(verts[i][0], verts[i][1], verts[i][2]);
          col.push(color[0], color[1], color[2], 1);
        }
      }
      if (pos.length > MAX_TRIANGLES * 9) throw new Error(`> ${MAX_TRIANGLES}`);
    }
  }
  if (!pos.length) throw new Error("0");
  return { pos, col };
}

/**
 * Put a parsed OBJ into footprint coordinates (mm, z = 0 on the board). Without placement data the
 * coordinates are used as they are. EasyEDA gives a rotation, a position on its canvas and a height;
 * its files do not share one zero level, so the lowest point is set on the board first. A position
 * that would leave the pads outside the model contradicts the footprint: it is not used, and
 * `offsetIgnored` gives its distance in mm.
 */
export function placeModel(model, placement, padCenter) {
  const pos = Float32Array.from(model.pos);
  const nums = (v) => String(v ?? "").split(",").map(Number);
  let offsetIgnored = null;
  if (placement?.c_rotation !== undefined || placement?.c_origin !== undefined) {
    const turn = nums(placement.c_rotation).map((a) => (Number.isFinite(a) ? a * RAD : 0));
    for (const [axis, i, j] of [[0, 1, 2], [1, 2, 0], [2, 0, 1]]) {
      const [c, s] = [Math.cos(turn[axis] || 0), Math.sin(turn[axis] || 0)];
      for (let k = 0; k < pos.length; k += 3) {
        const [a, b] = [pos[k + i], pos[k + j]];
        pos[k + i] = a * c - b * s;
        pos[k + j] = a * s + b * c;
      }
    }
    const box = boundsOf(pos);
    const [o, f] = [nums(placement.c_origin), nums(placement.fp_origin)];
    let shift = [(o[0] - f[0]) * EASYEDA_UNIT_MM, (f[1] - o[1]) * EASYEDA_UNIT_MM]; // canvas y points down
    if (!shift.every(Number.isFinite)) shift = [0, 0];
    const covers = [0, 1].every((k) => padCenter[k] >= box[k] + shift[k] && padCenter[k] <= box[k + 3] + shift[k]);
    if (!covers) {
      offsetIgnored = Math.hypot(shift[0] - padCenter[0], shift[1] - padCenter[1]);
      shift = [0, 1].map((k) => padCenter[k] - 0.5 * (box[k] + box[k + 3]));
    }
    const lift = (Number(placement.z) || 0) * EASYEDA_UNIT_MM - box[2];
    for (let k = 0; k < pos.length; k += 3) {
      pos[k] += shift[0];
      pos[k + 1] += shift[1];
      pos[k + 2] += lift;
    }
  }
  const norm = new Float32Array(pos.length);
  for (let k = 0; k < pos.length; k += 9) {
    const u = [pos[k + 3] - pos[k], pos[k + 4] - pos[k + 1], pos[k + 5] - pos[k + 2]];
    const v = [pos[k + 6] - pos[k], pos[k + 7] - pos[k + 1], pos[k + 8] - pos[k + 2]];
    const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    const l = Math.hypot(...n) || 1;
    for (let q = 0; q < 9; q++) norm[k + q] = n[q % 3] / l;
  }
  return { pos, norm, col: Float32Array.from(model.col), box: boundsOf(pos), offsetIgnored };
}

function boundsOf(pos) {
  const box = newBox();
  for (let k = 0; k < pos.length; k += 3) grow(box, [pos[k], pos[k + 1], pos[k + 2]]);
  return box;
}

/** Smallest power of two (mipmaps need one in WebGL1) with room for `need` pixels, in [256, max]. */
const texSize = (need, max) => clamp(2 ** Math.ceil(Math.log2(Math.max(1, need))), 256, max);

/** Locations of the attributes and uniforms of a program by name. */
export const programNames = (gl, prog, attrs, uniforms) => ({
  prog,
  ...Object.fromEntries(attrs.map((n) => [n, gl.getAttribLocation(prog, n)])),
  ...Object.fromEntries(uniforms.map((n) => [n, gl.getUniformLocation(prog, n)])),
});

export class Board3D {
  /** `onChange` runs when the WebGL context is lost or comes back. */
  constructor(canvas, onChange) {
    this.canvas = canvas;
    this.gl = null;
    this.cam = { yaw: -65 * RAD, pitch: 42 * RAD, dist: 100, target: [0, 0, 0] };
    this.scene = null;
    this.models = new Map(); // key -> placed model
    this.parts = [];
    /** `(ctx, side, mmPerPixel) => bool` paints a colour map over a face, in board millimetres. */
    this.overlay = null;
    canvas.addEventListener("webglcontextlost", (e) => {
      e.preventDefault(); // allows the context to be restored
      this.gl = null;
      onChange();
    });
    canvas.addEventListener("webglcontextrestored", () => {
      this._init();
      onChange();
    });
    this._init();
  }

  get ready() {
    return Boolean(this.gl);
  }

  _init() {
    const opts = { alpha: false, antialias: true, preserveDrawingBuffer: true };
    const gl = this.canvas.getContext("webgl", opts) || this.canvas.getContext("experimental-webgl", opts);
    if (!gl || gl.isContextLost()) return;
    const mesh = compileProgram(gl, BODY_VERT, BODY_FRAG);
    const face = compileProgram(gl, FACE_VERT, FACE_FRAG);
    if (!mesh || !face) return;
    const names = (prog, attrs, uniforms) => programNames(gl, prog, attrs, uniforms);
    this.gl = gl;
    this.meshProg = names(mesh, ["aPosition", "aNormal", "aColor"], ["uMVP", "uModel", "uEye"]);
    this.faceProg = names(face, ["aPosition", "aUv"], ["uMVP", "uTex", "uEye", "uSide", "uFlat", "uAlpha", "uClip", "uTexel", "uFinish"]);
    this.gpu = { mesh: null, faces: [], models: new Map() };
  }

  _upload({ pos, norm, col }) {
    const gl = this.gl;
    const make = (data) => {
      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, data instanceof Float32Array ? data : new Float32Array(data), gl.STATIC_DRAW);
      return buf;
    };
    return { pos: make(pos), norm: make(norm), col: make(col), count: pos.length / 3 };
  }

  _free(set) {
    for (const k of ["pos", "norm", "col"]) if (set?.[k]) this.gl.deleteBuffer(set[k]);
  }

  /**
   * Build the board. `sides` holds the painted sides (`buildSide`), `look` the mask and finish, and
   * `models` maps a part id to a key of `this.models` for parts with a downloaded model.
   */
  setScene(doc, sides, look, models) {
    if (!this.ready) return;
    const [x0, y0, x1, y1] = doc.outlinePoly.reduce(
      (b, [x, y]) => [Math.min(b[0], x), Math.min(b[1], y), Math.max(b[2], x), Math.max(b[3], y)],
      [Infinity, Infinity, -Infinity, -Infinity],
    );
    const thick = Number(doc.raw.board?.thickness_mm) > 0 ? Number(doc.raw.board.thickness_mm) : 1.6;
    this.scene = { x0, y0, x1, y1, thick, outline: doc.outlinePoly };

    const mesh = new Mesh();
    const edge = rgb(LAMINATE);
    const plating = metal(rgb(FINISHES[look.finish] || FINISHES.copper), 0.35);
    mesh.wall(doc.outlinePoly, 0, thick, edge);
    const { round, polys } = boardHoles(doc);
    const segments = round.length > 2000 ? 8 : 20;
    for (const h of round) {
      if (h.side === undefined) mesh.wall(ringOf(h.x, h.y, h.r, segments), 0, thick, h.plated ? plating : edge);
    }
    for (const h of polys) mesh.wall(h.pts, 0, thick, h.plated ? plating : edge);

    const bodies = mesh.pos.length / 3; // vertices before the first body
    this.parts = [];
    this.shadows = { top: [], bottom: [] };
    for (const part of doc.parts) {
      const bottom = part.side === "bottom";
      const at = (x, y, z) => [...localToWorld(part, x, y), bottom ? -z : thick + z];
      const fp = doc.raw.footprints?.[part.footprintRef];
      const key = models.get(part.id);
      const model = this.models.get(key);
      const entry = { id: part.id, refdes: part.refdes, kind: "none", box: newBox() };
      let local = null;
      if (model) {
        entry.kind = "obj";
        entry.key = key;
        entry.offsetIgnored = model.offsetIgnored;
        local = model.box;
        const [o, ex, ey] = [at(0, 0, 0), at(1, 0, 0), at(0, 1, 0)];
        const up = bottom ? -1 : 1;
        entry.matrix = new Float32Array([
          ex[0] - o[0], ex[1] - o[1], 0, 0, ey[0] - o[0], ey[1] - o[1], 0, 0, 0, 0, up, 0, o[0], o[1], o[2], 1,
        ]);
      } else {
        const outline = bodyOutline(fp);
        if (outline) {
          entry.kind = "generated";
          entry.from = outline.from;
          const h = bodyHeight(outline.box);
          if (doc.parts.length > DETAIL_PARTS) addBlock(mesh, fp, outline, at);
          else {
            const pads = (fp.pads || []).map((p) => ({ ...p, box: padBox(p) }));
            addPartBody(mesh, { fp, refdes: part.refdes, outline, pads, height: h, at });
          }
          this.shadows[bottom ? "bottom" : "top"].push(outlineRing(outline.box).map(([x, y]) => localToWorld(part, x, y)));
          const b = outline.box;
          local = [b[0], b[1], 0, b[2], b[3], h];
        }
      }
      if (local) {
        entry.size = [local[3] - local[0], local[4] - local[1], local[5] - local[2]];
        for (const x of [local[0], local[3]]) {
          for (const y of [local[1], local[4]]) for (const z of [local[2], local[5]]) grow(entry.box, at(x, y, z));
        }
      }
      this.parts.push(entry);
    }
    this._free(this.gpu.mesh);
    this.gpu.mesh = { ...this._upload(mesh), bodies };
    this.triangles = mesh.pos.length / 9;
    this.setLook(sides, look);
  }

  /** Repaint both board faces. */
  setLook(sides, look) {
    const gl = this.gl;
    if (!gl || !this.scene) return;
    for (const f of this.gpu.faces) {
      gl.deleteTexture(f.tex);
      gl.deleteBuffer(f.buf);
    }
    const { x0, y0, x1, y1, thick } = this.scene;
    const [w, h] = [x1 - x0, y1 - y0];
    this.finish = rgb(FINISHES[look.finish] || FINISHES.copper);
    const max = Math.min(4096, gl.getParameter(gl.MAX_TEXTURE_SIZE));
    const canvas = document.createElement("canvas");
    canvas.width = texSize(w * 32, max);
    canvas.height = texSize(h * 32, max);
    this.texel = [1 / canvas.width, 1 / canvas.height];
    const ctx = canvas.getContext("2d");
    const aniso = gl.getExtension("EXT_texture_filter_anisotropic");
    this.gpu.faces = [["top", thick, 1], ["bottom", 0, -1]].map(([side, z, sign]) => {
      const [sx, sy] = [canvas.width / w, canvas.height / h];
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      ctx.setTransform(sx, 0, 0, -sy, -x0 * sx, y1 * sy);
      paintSide(ctx, sides[side], look);
      ctx.save();
      ctx.globalCompositeOperation = "source-atop"; // holes stay open
      const flat = Boolean(this.overlay?.(ctx, side, 2.5 * Math.max(1 / sx, 1 / sy)));
      if (!flat) this._paintShadows(ctx, side);
      ctx.restore();
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, canvas);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      if (aniso) gl.texParameterf(gl.TEXTURE_2D, aniso.TEXTURE_MAX_ANISOTROPY_EXT, 4);
      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([
        x0, y0, z, 0, 0, x1, y0, z, 1, 0, x0, y1, z, 0, 1, x1, y1, z, 1, 1,
      ]), gl.STATIC_DRAW);
      return { tex, buf, sign, flat };
    });
  }

  /** Soft contact shadow of the bodies on the board, painted into the face. */
  _paintShadows(ctx, side) {
    const m = ctx.getTransform();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.shadowColor = "rgba(0, 0, 0, 0.55)";
    ctx.shadowBlur = 0.7 * Math.abs(m.a);
    ctx.fillStyle = "rgba(0, 0, 0, 0.5)";
    for (const ring of this.shadows?.[side] || []) {
      ctx.beginPath();
      for (const [x, y] of ring) ctx.lineTo(m.a * x + m.e, m.d * y + m.f);
      ctx.closePath();
      ctx.fill();
    }
  }

  /** Show the whole board: "top", "bottom", or "free" (from above at an angle). */
  fit(view) {
    if (!this.scene) return;
    const { x0, y0, x1, y1, thick } = this.scene;
    const [w, h] = [x1 - x0, y1 - y0];
    const aspect = this.canvas.clientWidth / Math.max(1, this.canvas.clientHeight);
    const half = Math.tan(0.5 * FOV);
    this.cam.target = [0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * thick];
    if (view === "free") {
      Object.assign(this.cam, { yaw: -65 * RAD, pitch: 42 * RAD, dist: (0.47 * Math.hypot(w, h)) / (Math.sin(0.5 * FOV) * Math.min(1, aspect)) });
    } else {
      // Seen from below the board is mirrored left to right, as in the 2D view
      const side = view === "bottom" ? -1 : 1;
      const dist = (0.56 * Math.max(h, w / aspect)) / half + thick;
      Object.assign(this.cam, { yaw: -90 * side * RAD, pitch: 89.9 * side * RAD, dist });
    }
  }

  orbit(dx, dy) {
    this.cam.yaw -= dx * 0.008;
    this.cam.pitch = clamp(this.cam.pitch + dy * 0.008, -89.9 * RAD, 89.9 * RAD);
  }

  zoom(factor) {
    if (!this.scene) return;
    const span = Math.hypot(this.scene.x1 - this.scene.x0, this.scene.y1 - this.scene.y0);
    this.cam.dist = clamp(this.cam.dist / factor, Math.max(2, 0.03 * span), 8 * span);
  }

  pan(dx, dy) {
    const { right, up } = this._basis();
    const mm = (2 * this.cam.dist * Math.tan(0.5 * FOV)) / Math.max(1, this.canvas.clientHeight);
    this.cam.target = this.cam.target.map((v, k) => v + (up[k] * dy - right[k] * dx) * mm);
  }

  _basis() {
    const { yaw, pitch, dist, target } = this.cam;
    const back = [Math.cos(pitch) * Math.cos(yaw), Math.cos(pitch) * Math.sin(yaw), Math.sin(pitch)];
    const l = Math.hypot(back[0], back[1]);
    const right = [-back[1] / l, back[0] / l, 0];
    const up = [back[1] * right[2] - back[2] * right[1], back[2] * right[0] - back[0] * right[2], back[0] * right[1] - back[1] * right[0]];
    return { back, right, up, eye: target.map((v, k) => v + dist * back[k]) };
  }

  _ray(px, py) {
    const { back, right, up, eye } = this._basis();
    const [w, h] = [this.canvas.clientWidth, this.canvas.clientHeight];
    const t = Math.tan(0.5 * FOV);
    const [u, v] = [((2 * px) / w - 1) * t * (w / h), (1 - (2 * py) / h) * t];
    return { eye, dir: [0, 1, 2].map((k) => right[k] * u + up[k] * v - back[k]) };
  }

  /** Board side turned to the viewer. */
  viewSide() {
    return this.cam.pitch < 0 ? "bottom" : "top";
  }

  /** Point of a board face under the pointer as `{ x, y, side }`, or null beside the board. */
  facePoint(px, py, ray = this._ray(px, py)) {
    if (!this.scene) return null;
    const { eye, dir } = ray;
    const side = dir[2] < 0 ? "top" : "bottom";
    const d = ((side === "top" ? this.scene.thick : 0) - eye[2]) / dir[2];
    const [x, y] = [eye[0] + d * dir[0], eye[1] + d * dir[1]];
    return d > 0 && pointInPolygon(x, y, this.scene.outline) ? { x, y, side } : null;
  }

  /** Part under the pointer (CSS pixels in the canvas), or null. */
  pick(px, py) {
    if (!this.scene) return null;
    const { eye, dir } = this._ray(px, py);
    const hit = (b) => {
      let [near, far] = [0, Infinity];
      for (let k = 0; k < 3; k++) {
        const [a, c] = [(b[k] - eye[k]) / dir[k], (b[k + 3] - eye[k]) / dir[k]];
        near = Math.max(near, Math.min(a, c));
        far = Math.min(far, Math.max(a, c));
      }
      return near <= far ? near : Infinity;
    };
    const { x0, y0, x1, y1, thick } = this.scene;
    let best = hit([x0, y0, 0, x1, y1, thick]) + 1e-3; // the board hides parts on its far side
    let found = null;
    for (const p of this.parts) {
      if (p.kind === "none") continue;
      const d = hit(p.box);
      if (d < best) [best, found] = [d, p];
    }
    return found;
  }

  /** Both painted board faces; `clip` and `alpha` are used by the assembly view. */
  _drawFaces(mvp, eye, clip = [0, 0, 0, 1], alpha = 1) {
    const gl = this.gl;
    const f = this.faceProg;
    gl.useProgram(f.prog);
    gl.uniformMatrix4fv(f.uMVP, false, mvp);
    gl.uniform3fv(f.uEye, eye);
    gl.uniform4fv(f.uClip, clip);
    gl.uniform1f(f.uAlpha, alpha);
    gl.uniform2fv(f.uTexel, this.texel);
    gl.uniform3fv(f.uFinish, this.finish);
    gl.uniform1i(f.uTex, 0);
    gl.activeTexture(gl.TEXTURE0);
    gl.enableVertexAttribArray(f.aPosition);
    gl.enableVertexAttribArray(f.aUv);
    for (const { tex, buf, sign, flat } of this.gpu.faces) {
      gl.uniform1f(f.uSide, sign);
      gl.uniform1f(f.uFlat, flat ? 1 : 0);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.vertexAttribPointer(f.aPosition, 3, gl.FLOAT, false, 20, 0);
      gl.vertexAttribPointer(f.aUv, 2, gl.FLOAT, false, 20, 12);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
    gl.disableVertexAttribArray(f.aPosition);
    gl.disableVertexAttribArray(f.aUv);
  }

  render() {
    const gl = this.gl;
    if (!gl || !this.scene) return false;
    const dpr = Math.min(Math.max(window.devicePixelRatio || 1, this.parts.length > DETAIL_PARTS ? 1 : 2), 2); // smooth edges
    const [w, h] = [Math.max(1, Math.round(this.canvas.clientWidth * dpr)), Math.max(1, Math.round(this.canvas.clientHeight * dpr))];
    if (this.canvas.width !== w || this.canvas.height !== h) [this.canvas.width, this.canvas.height] = [w, h];
    const { eye } = this._basis();
    const { dist, target } = this.cam;
    const span = Math.hypot(this.scene.x1 - this.scene.x0, this.scene.y1 - this.scene.y0);
    const proj = mat4Perspective(FOV, w / h, Math.max(0.05, 0.04 * dist), dist + 4 * span + 50);
    const mvp = mat4Multiply(proj, mat4LookAt(eye, target, [0, 0, 1]));

    gl.viewport(0, 0, w, h);
    gl.clearColor(0.075, 0.095, 0.125, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);

    const m = this.meshProg;
    gl.useProgram(m.prog);
    const meshOn = (on) => {
      for (const n of ["aPosition", "aNormal", "aColor"]) gl[on ? "enableVertexAttribArray" : "disableVertexAttribArray"](m[n]);
    };
    meshOn(true);
    gl.uniform3fv(m.uEye, eye);
    const draw = (set, matrix, model, from = 0, to = set.count) => {
      gl.uniformMatrix4fv(m.uMVP, false, matrix);
      gl.uniformMatrix4fv(m.uModel, false, model);
      for (const [n, buf, size] of [["aPosition", set.pos, 3], ["aNormal", set.norm, 3], ["aColor", set.col, 4]]) {
        gl.bindBuffer(gl.ARRAY_BUFFER, buf);
        gl.vertexAttribPointer(m[n], size, gl.FLOAT, false, 0, 0);
      }
      gl.drawArrays(gl.TRIANGLES, from, to - from);
    };
    const { mesh } = this.gpu;
    draw(mesh, mvp, IDENTITY, 0, mesh.bodies);
    const drawBodies = () => {
      draw(mesh, mvp, IDENTITY, mesh.bodies);
      for (const p of this.parts) {
        if (p.kind !== "obj") continue;
        if (!this.gpu.models.has(p.key)) this.gpu.models.set(p.key, this._upload(this.models.get(p.key)));
        draw(this.gpu.models.get(p.key), mat4Multiply(mvp, p.matrix), p.matrix); // one buffer per model
      }
    };
    const seeThrough = this.gpu.faces.some((q) => q.flat); // a colour map must not hide under the parts
    if (!seeThrough) drawBodies();
    meshOn(false);

    this._drawFaces(mvp, eye);
    if (seeThrough) {
      gl.useProgram(m.prog);
      meshOn(true);
      gl.colorMask(false, false, false, false); // depth first, so only the nearest surface is blended
      drawBodies();
      gl.colorMask(true, true, true, true);
      gl.depthFunc(gl.LEQUAL);
      gl.enable(gl.BLEND);
      gl.blendColor(0, 0, 0, 0.3);
      gl.blendFunc(gl.CONSTANT_ALPHA, gl.ONE_MINUS_CONSTANT_ALPHA);
      drawBodies();
      gl.disable(gl.BLEND);
      gl.depthFunc(gl.LESS);
      meshOn(false);
    }
    return true;
  }
}
