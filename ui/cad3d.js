// Custom WebGL1 3D CAD & Detector Viewport + Parametric Feature Tree Panel.
// Zero external dependencies (no three.js); falls back cleanly to Canvas2D in app.js
// whenever WebGL is unavailable in the browser.

const $ = (id) => document.getElementById(id);
const tr = (key, vars) => (typeof window !== "undefined" && window.dfT ? window.dfT(key, vars) : key);

function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[c]);
}

function parseRgba(str, fallback = [0.22, 0.74, 0.97, 1.0]) {
  if (!str) return fallback;
  const s = String(str).trim();
  if (s.startsWith("#")) {
    const hex = s.slice(1);
    if (hex.length === 6) {
      return [
        parseInt(hex.slice(0, 2), 16) / 255,
        parseInt(hex.slice(2, 4), 16) / 255,
        parseInt(hex.slice(4, 6), 16) / 255,
        1.0,
      ];
    }
    if (hex.length === 3) {
      return [
        parseInt(hex[0] + hex[0], 16) / 255,
        parseInt(hex[1] + hex[1], 16) / 255,
        parseInt(hex[2] + hex[2], 16) / 255,
        1.0,
      ];
    }
  }
  const m = s.match(/rgba?\(([^)]+)\)/i);
  if (m) {
    const p = m[1].split(",").map((x) => parseFloat(x.trim()));
    if (p.length >= 3 && p.every(Number.isFinite)) {
      return [p[0] / 255, p[1] / 255, p[2] / 255, p.length >= 4 ? p[3] : 1.0];
    }
  }
  return fallback;
}

// ---- Minimal column-major 4x4 matrix math for WebGL1 ----

function mat4Perspective(fovRad, aspect, near, far) {
  const f = 1.0 / Math.tan(fovRad * 0.5);
  const nf = 1.0 / (near - far);
  return new Float32Array([
    f / Math.max(1e-4, aspect), 0, 0, 0,
    0, f, 0, 0,
    0, 0, (far + near) * nf, -1,
    0, 0, 2 * far * near * nf, 0,
  ]);
}

function mat4LookAt(eye, center, up) {
  let zx = eye[0] - center[0];
  let zy = eye[1] - center[1];
  let zz = eye[2] - center[2];
  let zLen = Math.hypot(zx, zy, zz) || 1;
  zx /= zLen;
  zy /= zLen;
  zz /= zLen;

  let xx = up[1] * zz - up[2] * zy;
  let xy = up[2] * zx - up[0] * zz;
  let xz = up[0] * zy - up[1] * zx;
  const xLen = Math.hypot(xx, xy, xz);
  if (xLen < 1e-6) {
    xx = 1;
    xy = 0;
    xz = 0;
  } else {
    xx /= xLen;
    xy /= xLen;
    xz /= xLen;
  }

  const yx = zy * xz - zz * xy;
  const yy = zz * xx - zx * xz;
  const yz = zx * xy - zy * xx;

  return new Float32Array([
    xx, yx, zx, 0,
    xy, yy, zy, 0,
    xz, yz, zz, 0,
    -(xx * eye[0] + xy * eye[1] + xz * eye[2]),
    -(yx * eye[0] + yy * eye[1] + yz * eye[2]),
    -(zx * eye[0] + zy * eye[1] + zz * eye[2]),
    1,
  ]);
}

function mat4Multiply(a, b) {
  const out = new Float32Array(16);
  for (let col = 0; col < 4; col++) {
    for (let row = 0; row < 4; row++) {
      out[col * 4 + row] =
        a[row] * b[col * 4] +
        a[4 + row] * b[col * 4 + 1] +
        a[8 + row] * b[col * 4 + 2] +
        a[12 + row] * b[col * 4 + 3];
    }
  }
  return out;
}

function applyEulerAndTranslate(pt, rotDeg, pos) {
  let [x, y, z] = pt;
  if (rotDeg && (rotDeg[0] || rotDeg[1] || rotDeg[2])) {
    const rx = (rotDeg[0] || 0) * (Math.PI / 180);
    const ry = (rotDeg[1] || 0) * (Math.PI / 180);
    const rz = (rotDeg[2] || 0) * (Math.PI / 180);
    const sx = Math.sin(rx), cx = Math.cos(rx);
    const sy = Math.sin(ry), cy = Math.cos(ry);
    const sz = Math.sin(rz), cz = Math.cos(rz);
    const y1 = cx * y - sx * z;
    const z1 = sx * y + cx * z;
    const x2 = cy * x + sy * z1;
    const z2 = -sy * x + cy * z1;
    const x3 = cz * x2 - sz * y1;
    const y3 = sz * x2 + cz * y1;
    x = x3;
    y = y3;
    z = z2;
  }
  return [x + (pos[0] || 0), y + (pos[1] || 0), z + (pos[2] || 0)];
}

function faceNormal(a, b, c) {
  const ux = b[0] - a[0], uy = b[1] - a[1], uz = b[2] - a[2];
  const vx = c[0] - a[0], vy = c[1] - a[1], vz = c[2] - a[2];
  const nx = uy * vz - uz * vy;
  const ny = uz * vx - ux * vz;
  const nz = ux * vy - uy * vx;
  const len = Math.hypot(nx, ny, nz) || 1;
  return [nx / len, ny / len, nz / len];
}

// ---- Shaders (GLSL ES 1.00) ----

const MESH_VERT_SRC = `
  attribute vec3 aPosition;
  attribute vec3 aNormal;
  attribute vec4 aColor;
  uniform mat4 uMVP;
  varying vec3 vNormal;
  varying vec4 vColor;
  void main() {
    gl_Position = uMVP * vec4(aPosition, 1.0);
    vNormal = aNormal;
    vColor = aColor;
  }
`;

const MESH_FRAG_SRC = `
  precision mediump float;
  varying vec3 vNormal;
  varying vec4 vColor;
  uniform vec3 uLightDir1;
  uniform vec3 uLightDir2;
  void main() {
    vec3 n = normalize(vNormal);
    float key = abs(dot(n, uLightDir1));
    float fill = max(0.0, dot(n, uLightDir2));
    float shade = 0.28 + 0.54 * key + 0.18 * fill;
    gl_FragColor = vec4(vColor.rgb * shade, vColor.a);
  }
`;

const LINE_VERT_SRC = `
  attribute vec3 aPosition;
  attribute vec4 aColor;
  uniform mat4 uMVP;
  varying vec4 vColor;
  void main() {
    gl_Position = uMVP * vec4(aPosition, 1.0);
    vColor = aColor;
  }
`;

const LINE_FRAG_SRC = `
  precision mediump float;
  varying vec4 vColor;
  void main() {
    gl_FragColor = vColor;
  }
`;

function compileProgram(gl, vertSrc, fragSrc) {
  const vs = gl.createShader(gl.VERTEX_SHADER);
  gl.shaderSource(vs, vertSrc);
  gl.compileShader(vs);
  if (!gl.getShaderParameter(vs, gl.COMPILE_STATUS)) {
    console.warn("WebGL vertex shader error:", gl.getShaderInfoLog(vs));
    gl.deleteShader(vs);
    return null;
  }
  const fs = gl.createShader(gl.FRAGMENT_SHADER);
  gl.shaderSource(fs, fragSrc);
  gl.compileShader(fs);
  if (!gl.getShaderParameter(fs, gl.COMPILE_STATUS)) {
    console.warn("WebGL fragment shader error:", gl.getShaderInfoLog(fs));
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    return null;
  }
  const prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    console.warn("WebGL link error:", gl.getProgramInfoLog(prog));
    gl.deleteProgram(prog);
    return null;
  }
  return prog;
}

class SceneBatch {
  constructor() {
    this.opPos = [];
    this.opNorm = [];
    this.opCol = [];
    this.trPos = [];
    this.trNorm = [];
    this.trCol = [];
    this.lnPos = [];
    this.lnCol = [];
  }

  pushLine(a, b, col) {
    this.lnPos.push(a[0], a[1], a[2], b[0], b[1], b[2]);
    this.lnCol.push(col[0], col[1], col[2], col[3], col[0], col[1], col[2], col[3]);
  }

  pushTri(a, b, c, col, translucent = false) {
    const n = faceNormal(a, b, c);
    const pos = translucent ? this.trPos : this.opPos;
    const norm = translucent ? this.trNorm : this.opNorm;
    const cols = translucent ? this.trCol : this.opCol;
    pos.push(a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]);
    norm.push(n[0], n[1], n[2], n[0], n[1], n[2], n[0], n[1], n[2]);
    cols.push(
      col[0], col[1], col[2], col[3],
      col[0], col[1], col[2], col[3],
      col[0], col[1], col[2], col[3]
    );
  }

  pushBox(pos, rotDeg, dx, dy, dz, strokeCol, fillCol, solid) {
    const hx = dx * 0.5, hy = dy * 0.5, hz = dz * 0.5;
    const corners = [
      [-hx, -hy, -hz], [hx, -hy, -hz], [hx, hy, -hz], [-hx, hy, -hz],
      [-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz],
    ].map((p) => applyEulerAndTranslate(p, rotDeg, pos));

    if (solid) {
      const faces = [
        [0, 2, 1], [0, 3, 2],
        [4, 5, 6], [4, 6, 7],
        [0, 1, 5], [0, 5, 4],
        [2, 3, 7], [2, 7, 6],
        [0, 4, 7], [0, 7, 3],
        [1, 2, 6], [1, 6, 5],
      ];
      const trans = fillCol[3] < 0.99;
      for (const [i0, i1, i2] of faces) {
        this.pushTri(corners[i0], corners[i1], corners[i2], fillCol, trans);
      }
    }

    const edges = [
      [0, 1], [1, 2], [2, 3], [3, 0],
      [4, 5], [5, 6], [6, 7], [7, 4],
      [0, 4], [1, 5], [2, 6], [3, 7],
    ];
    for (const [a, b] of edges) {
      this.pushLine(corners[a], corners[b], strokeCol);
    }
  }

  pushCylinder(pos, rotDeg, r, len, strokeCol, fillCol, solid, segs = 28) {
    const hz = len * 0.5;
    const bot = [];
    const top = [];
    for (let i = 0; i < segs; i++) {
      const ang = (i / segs) * Math.PI * 2;
      const cx = r * Math.cos(ang);
      const cy = r * Math.sin(ang);
      bot.push(applyEulerAndTranslate([cx, cy, -hz], rotDeg, pos));
      top.push(applyEulerAndTranslate([cx, cy, hz], rotDeg, pos));
    }
    const cBot = applyEulerAndTranslate([0, 0, -hz], rotDeg, pos);
    const cTop = applyEulerAndTranslate([0, 0, hz], rotDeg, pos);

    const trans = fillCol[3] < 0.99;
    const edgeStep = segs > 10 ? Math.max(1, Math.floor(segs / 8)) : 1;
    for (let i = 0; i < segs; i++) {
      const j = (i + 1) % segs;
      if (solid) {
        this.pushTri(bot[i], bot[j], top[j], fillCol, trans);
        this.pushTri(bot[i], top[j], top[i], fillCol, trans);
        this.pushTri(cBot, bot[j], bot[i], fillCol, trans);
        this.pushTri(cTop, top[i], top[j], fillCol, trans);
      }
      this.pushLine(bot[i], bot[j], strokeCol);
      this.pushLine(top[i], top[j], strokeCol);
      if (i % edgeStep === 0) {
        this.pushLine(bot[i], top[i], strokeCol);
      }
    }
  }

  pushStlTriangles(pos, rotDeg, triangles, strokeCol, fillCol, solid) {
    if (!triangles || triangles.length === 0) return;
    let minX = Infinity, maxX = -Infinity;
    let minY = Infinity, maxY = -Infinity;
    let minZ = Infinity, maxZ = -Infinity;
    for (const t of triangles) {
      for (const v of [t.v0, t.v1, t.v2]) {
        if (v[0] < minX) minX = v[0];
        if (v[0] > maxX) maxX = v[0];
        if (v[1] < minY) minY = v[1];
        if (v[1] > maxY) maxY = v[1];
        if (v[2] < minZ) minZ = v[2];
        if (v[2] > maxZ) maxZ = v[2];
      }
    }
    const cx = 0.5 * (minX + maxX);
    const cy = 0.5 * (minY + maxY);
    const cz = 0.5 * (minZ + maxZ);
    const trans = fillCol[3] < 0.99;
    const showEdges = !solid || triangles.length <= 600;
    const edgeCol = solid ? [strokeCol[0], strokeCol[1], strokeCol[2], 0.32] : strokeCol;
    for (const t of triangles) {
      const a = applyEulerAndTranslate([t.v0[0] - cx, t.v0[1] - cy, t.v0[2] - cz], rotDeg, pos);
      const b = applyEulerAndTranslate([t.v1[0] - cx, t.v1[1] - cy, t.v1[2] - cz], rotDeg, pos);
      const c = applyEulerAndTranslate([t.v2[0] - cx, t.v2[1] - cy, t.v2[2] - cz], rotDeg, pos);
      if (solid) this.pushTri(a, b, c, fillCol, trans);
      if (showEdges) {
        this.pushLine(a, b, edgeCol);
        this.pushLine(b, c, edgeCol);
        this.pushLine(c, a, edgeCol);
      }
    }
  }

  pushIndexedMesh(vertices, triangles, solid, fillCol, wireCol) {
    if (!vertices?.length || !triangles?.length) return;
    // Center mesh at origin for clean orbit inspection
    let minX = Infinity, maxX = -Infinity;
    let minY = Infinity, maxY = -Infinity;
    let minZ = Infinity, maxZ = -Infinity;
    for (const v of vertices) {
      if (v[0] < minX) minX = v[0];
      if (v[0] > maxX) maxX = v[0];
      if (v[1] < minY) minY = v[1];
      if (v[1] > maxY) maxY = v[1];
      if (v[2] < minZ) minZ = v[2];
      if (v[2] > maxZ) maxZ = v[2];
    }
    const cx = 0.5 * (minX + maxX);
    const cy = 0.5 * (minY + maxY);
    const cz = 0.5 * (minZ + maxZ);
    const shifted = vertices.map((v) => [v[0] - cx, v[1] - cy, v[2] - cz]);
    const trans = fillCol[3] < 0.99;
    const edgeCol = solid ? [wireCol[0], wireCol[1], wireCol[2], 0.28] : wireCol;
    const drawAllEdges = !solid || triangles.length <= 2500;

    for (const [ia, ib, ic] of triangles) {
      const a = shifted[ia], b = shifted[ib], c = shifted[ic];
      if (!a || !b || !c) continue;
      if (solid) this.pushTri(a, b, c, fillCol, trans);
      if (drawAllEdges) {
        this.pushLine(a, b, edgeCol);
        this.pushLine(b, c, edgeCol);
        this.pushLine(c, a, edgeCol);
      }
    }
    return {
      span: Math.max(maxX - minX, maxY - minY, maxZ - minZ, 4),
    };
  }
}

class WebGL3DViewer {
  constructor(canvas) {
    this.canvas = canvas;
    this.gl = null;
    this.meshProg = null;
    this.lineProg = null;
    this.buffers = null;
    this.pan = [0, 0, 0];
    this.init(canvas);
  }

  init(canvas) {
    if (!canvas) return;
    const opts = { alpha: false, antialias: true, preserveDrawingBuffer: true };
    const gl = canvas.getContext("webgl", opts) || canvas.getContext("experimental-webgl", opts);
    if (!gl) return;

    const meshProg = compileProgram(gl, MESH_VERT_SRC, MESH_FRAG_SRC);
    const lineProg = compileProgram(gl, LINE_VERT_SRC, LINE_FRAG_SRC);
    if (!meshProg || !lineProg) return;

    this.gl = gl;
    this.meshProg = meshProg;
    this.lineProg = lineProg;
    this.meshLoc = {
      aPos: gl.getAttribLocation(meshProg, "aPosition"),
      aNorm: gl.getAttribLocation(meshProg, "aNormal"),
      aCol: gl.getAttribLocation(meshProg, "aColor"),
      uMVP: gl.getUniformLocation(meshProg, "uMVP"),
      uLight1: gl.getUniformLocation(meshProg, "uLightDir1"),
      uLight2: gl.getUniformLocation(meshProg, "uLightDir2"),
    };
    this.lineLoc = {
      aPos: gl.getAttribLocation(lineProg, "aPosition"),
      aCol: gl.getAttribLocation(lineProg, "aColor"),
      uMVP: gl.getUniformLocation(lineProg, "uMVP"),
    };
    this.buffers = {
      pos: gl.createBuffer(),
      norm: gl.createBuffer(),
      col: gl.createBuffer(),
      lnPos: gl.createBuffer(),
      lnCol: gl.createBuffer(),
    };
  }

  isReady() {
    return Boolean(this.gl && this.meshProg && this.lineProg);
  }

  resetPan() {
    this.pan = [0, 0, 0];
  }

  render(batch, cam, sceneSpan) {
    if (!this.isReady()) return false;
    const gl = this.gl;
    const canvas = this.canvas;
    const dpr = window.devicePixelRatio || 1;
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(260, Math.floor(rect.width));
    const h = Math.max(180, Math.floor(rect.height));
    const pw = Math.floor(w * dpr);
    const ph = Math.floor(h * dpr);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw;
      canvas.height = ph;
    }

    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0.028, 0.043, 0.071, 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.disable(gl.CULL_FACE);

    const span = Math.max(sceneSpan || 20, 6);
    const dist = (span * 2.15) / Math.max(0.25, cam.zoom || 1.0);
    const cp = Math.cos(cam.pitch), sp = Math.sin(cam.pitch);
    const cy = Math.cos(cam.yaw), sy = Math.sin(cam.yaw);
    const target = this.pan;
    const eye = [
      target[0] + dist * sy * cp,
      target[1] + dist * sp,
      target[2] + dist * cy * cp,
    ];

    const aspect = w / h;
    const proj = mat4Perspective((40 * Math.PI) / 180, aspect, Math.max(0.05, span * 0.005), span * 80);
    const view = mat4LookAt(eye, target, [0, 1, 0]);
    const mvp = mat4Multiply(proj, view);

    const drawTriangles = (posArr, normArr, colArr, translucent) => {
      if (posArr.length === 0) return;
      gl.useProgram(this.meshProg);
      gl.uniformMatrix4fv(this.meshLoc.uMVP, false, mvp);
      gl.uniform3f(this.meshLoc.uLight1, 0.45, 0.72, 0.53);
      gl.uniform3f(this.meshLoc.uLight2, -0.55, -0.35, -0.76);

      if (translucent) {
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
        gl.depthMask(false);
      } else {
        gl.disable(gl.BLEND);
        gl.depthMask(true);
      }

      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers.pos);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(posArr), gl.DYNAMIC_DRAW);
      gl.enableVertexAttribArray(this.meshLoc.aPos);
      gl.vertexAttribPointer(this.meshLoc.aPos, 3, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers.norm);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(normArr), gl.DYNAMIC_DRAW);
      gl.enableVertexAttribArray(this.meshLoc.aNorm);
      gl.vertexAttribPointer(this.meshLoc.aNorm, 3, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers.col);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(colArr), gl.DYNAMIC_DRAW);
      gl.enableVertexAttribArray(this.meshLoc.aCol);
      gl.vertexAttribPointer(this.meshLoc.aCol, 4, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.TRIANGLES, 0, posArr.length / 3);
      gl.depthMask(true);
    };

    const drawLines = (posArr, colArr) => {
      if (posArr.length === 0) return;
      gl.useProgram(this.lineProg);
      gl.uniformMatrix4fv(this.lineLoc.uMVP, false, mvp);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(true);

      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers.lnPos);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(posArr), gl.DYNAMIC_DRAW);
      gl.enableVertexAttribArray(this.lineLoc.aPos);
      gl.vertexAttribPointer(this.lineLoc.aPos, 3, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers.lnCol);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(colArr), gl.DYNAMIC_DRAW);
      gl.enableVertexAttribArray(this.lineLoc.aCol);
      gl.vertexAttribPointer(this.lineLoc.aCol, 4, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.LINES, 0, posArr.length / 3);
    };

    // Pass 1: opaque solids (parametric CAD mesh or solid parts)
    drawTriangles(batch.opPos, batch.opNorm, batch.opCol, false);
    // Pass 2: crisp wireframe, coordinate axes, reference grid, beam & Geant4 tracks
    drawLines(batch.lnPos, batch.lnCol);
    // Pass 3: translucent volumes (detector crystal/shields so internal tracks stay visible)
    drawTriangles(batch.trPos, batch.trNorm, batch.trCol, true);
    return true;
  }
}

// ---- Module State ----

let viewer = null;
let lastSceneContext = null;
let availableTrees = [];
let activeTreePath = "";
let activeTreeData = null;
let suppressedSet = new Set();
let paramOverrides = {};
let previewFeatureId = null;
let highlightedGeoId = null;
let panDragging = false;
let panLastX = 0;
let panLastY = 0;

const SHIELD_COLORS = {
  Pb: ["rgba(148, 163, 184, 0.92)", "rgba(100, 116, 139, 0.34)"],
  W: ["rgba(129, 140, 248, 0.92)", "rgba(99, 102, 241, 0.32)"],
  Cu: ["rgba(251, 146, 60, 0.92)", "rgba(234, 88, 12, 0.28)"],
  Al: ["rgba(226, 232, 240, 0.88)", "rgba(203, 213, 225, 0.24)"],
  Fe: ["rgba(156, 163, 175, 0.90)", "rgba(107, 114, 128, 0.28)"],
  HDPE: ["rgba(45, 212, 191, 0.88)", "rgba(20, 184, 166, 0.22)"],
  Water: ["rgba(56, 189, 248, 0.85)", "rgba(14, 165, 233, 0.20)"],
  Concrete: ["rgba(214, 211, 209, 0.85)", "rgba(168, 162, 158, 0.26)"],
};

function kindLabel(kind) {
  switch (kind) {
    case "primitive": return tr("ftPrimitive");
    case "extrude": return tr("ftExtrude");
    case "revolve": return tr("ftRevolve");
    case "chamfer": return tr("ftChamfer");
    case "boolean": return tr("ftBoolean");
    case "linear-pattern":
    case "grid-pattern":
    case "circular-pattern":
      return tr("ftPattern");
    case "transform": return tr("ftTransform");
    default: return kind || "?";
  }
}

function updateRendererBadge() {
  const badge = $("cad3dRendererBadge");
  if (!badge) return;
  badge.textContent = viewer?.isReady() ? "WebGL" : "2D";
}

function buildSceneBatch(ctx) {
  const { project, cadMeshCache, tracks, solid3dMode, evalParam } = ctx;
  const batch = new SceneBatch();

  // If a parametric CAD feature tree is loaded, render its watertight mesh prominently.
  if (activeTreeData && activeTreeData.vertices?.length && activeTreeData.triangles?.length) {
    const isPreview = activeTreeData.active_feature !== activeTreeData.output_id;
    const fillCol = isPreview
      ? [0.96, 0.62, 0.04, 0.96]
      : [0.22, 0.68, 0.92, 0.96];
    const wireCol = isPreview
      ? [0.99, 0.83, 0.30, 0.95]
      : [0.56, 0.86, 0.99, 0.92];
    const info = batch.pushIndexedMesh(
      activeTreeData.vertices,
      activeTreeData.triangles,
      solid3dMode,
      fillCol,
      wireCol
    );
    const span = Math.max(info?.span || 20, 8);
    pushAxesAndGrid(batch, span);
    return { batch, span };
  }

  if (!project) return { batch, span: 20 };

  const scintNode = project.geometry?.find((g) => g.role === "scintillator") || project.geometry?.[0];
  let zLen = 20;
  if (scintNode?.shape?.kind === "cylinder" || scintNode?.shape?.kind === "hex-prism") {
    const v = evalParam(scintNode.shape.length_mm);
    if (v != null) zLen = v;
  } else if (scintNode?.shape?.kind === "external-cad") {
    const cached = cadMeshCache?.get(`${scintNode.shape.path}|${scintNode.shape.unit || "mm"}`);
    zLen = cached ? Math.max(...cached.summary.size_mm) : 20;
  } else if (scintNode?.shape) {
    const v = evalParam(scintNode.shape.z_mm);
    if (v != null) zLen = v;
  }
  const maxDim = Math.max(zLen, 12);

  pushAxesAndGrid(batch, maxDim);

  // Shielding & collimator layers
  const shields = Array.isArray(project.shielding_layers) ? project.shielding_layers : [];
  let shieldCursorZ = -zLen * 0.5 - 2.0;
  const slabSpan = Math.max(8, zLen * 0.45);
  for (let si = shields.length - 1; si >= 0; si--) {
    const lay = shields[si];
    const thick = Math.max(0.6, Math.min(Number(lay.thickness_mm) || 0, maxDim * 0.6));
    const zMid = shieldCursorZ - thick * 0.5;
    const [stRaw, flRaw] = SHIELD_COLORS[lay.material] || SHIELD_COLORS.Pb;
    const isHi = highlightedGeoId === `shield:${si}`;
    const stCol = isHi ? [0.99, 0.88, 0.28, 1.0] : parseRgba(stRaw);
    const flCol = isHi ? [0.99, 0.88, 0.28, 0.42] : parseRgba(flRaw);
    batch.pushBox([0, 0, zMid], [0, 0, 0], slabSpan, slabSpan, thick, stCol, flCol, solid3dMode);

    if (lay.aperture_mm && lay.aperture_mm > 0) {
      const rAp = Math.min(lay.aperture_mm * 0.5, slabSpan * 0.48);
      const apCol = [0.99, 0.88, 0.28, 0.95];
      const segs = 24;
      for (let k = 0; k < segs; k++) {
        const a0 = (k / segs) * Math.PI * 2;
        const a1 = ((k + 1) / segs) * Math.PI * 2;
        batch.pushLine(
          [rAp * Math.cos(a0), rAp * Math.sin(a0), zMid - thick * 0.5],
          [rAp * Math.cos(a1), rAp * Math.sin(a1), zMid - thick * 0.5],
          apCol
        );
      }
    }
    shieldCursorZ -= thick + 1.0;
  }

  // Primary radiation beam line
  batch.pushLine([0, 0, shieldCursorZ - 8], [0, 0, -zLen * 0.5 - 1], [0.99, 0.88, 0.28, 1.0]);

  // Project geometry nodes
  for (const g of project.geometry || []) {
    const pos = g.position_mm || [0, 0, 0];
    const rot = g.rotation_deg || [0, 0, 0];
    const isScint = g.role === "scintillator";
    const isHi = highlightedGeoId === g.id;
    const strokeCol = isHi
      ? [0.20, 0.95, 0.65, 1.0]
      : isScint
        ? [0.22, 0.74, 0.97, 0.92]
        : [0.96, 0.62, 0.04, 0.92];
    const fillCol = isHi
      ? [0.20, 0.95, 0.65, 0.36]
      : isScint
        ? [0.22, 0.74, 0.97, 0.22]
        : [0.96, 0.62, 0.04, 0.30];

    if (g.shape.kind === "cylinder") {
      const r = evalParam(g.shape.radius_mm);
      const len = evalParam(g.shape.length_mm);
      if (r != null && len != null) {
        batch.pushCylinder(
          pos,
          rot,
          r,
          len,
          strokeCol,
          fillCol,
          solid3dMode,
          28
        );
      }
    } else if (g.shape.kind === "hex-prism") {
      const af = evalParam(g.shape.across_flats_mm);
      const len = evalParam(g.shape.length_mm);
      if (af != null && len != null) {
        batch.pushCylinder(
          pos,
          rot,
          af / Math.sqrt(3),
          len,
          strokeCol,
          fillCol,
          solid3dMode,
          6
        );
      }
    } else if (g.shape.kind === "box") {
      const dx = evalParam(g.shape.x_mm);
      const dy = evalParam(g.shape.y_mm);
      const dz = evalParam(g.shape.z_mm);
      if (dx != null && dy != null && dz != null) {
        batch.pushBox(
          pos,
          rot,
          dx,
          dy,
          dz,
          strokeCol,
          fillCol,
          solid3dMode
        );
      }
    } else if (g.shape.kind === "external-cad") {
      const cached = cadMeshCache?.get(`${g.shape.path}|${g.shape.unit || "mm"}`);
      if (cached && cached.triangles?.length) {
        const stlFill = isHi ? [0.20, 0.95, 0.65, 0.55] : [0.24, 0.66, 0.92, 0.58];
        batch.pushStlTriangles(pos, rot, cached.triangles, strokeCol, stlFill, solid3dMode);
      }
    }
  }

  // Geant4 particle tracks
  for (const track of tracks || []) {
    const pts = track.points || [];
    for (let i = 1; i < pts.length; i++) {
      const a = pts[i - 1];
      const b = pts[i];
      const pdg = b[3];
      const col =
        pdg === 22
          ? [0.22, 0.74, 0.97, 0.95]
          : pdg === 11
            ? [0.96, 0.62, 0.04, 0.95]
            : pdg === -11
              ? [0.93, 0.28, 0.60, 0.95]
              : [0.29, 0.87, 0.50, 0.95];
      batch.pushLine([a[0], a[1], a[2]], [b[0], b[1], b[2]], col);
    }
  }

  return { batch, span: maxDim };
}

function pushAxesAndGrid(batch, span) {
  const axLen = span * 0.75;
  batch.pushLine([0, 0, 0], [axLen, 0, 0], [0.94, 0.27, 0.27, 0.95]); // X
  batch.pushLine([0, 0, 0], [0, axLen, 0], [0.13, 0.77, 0.37, 0.95]); // Y
  batch.pushLine([0, 0, 0], [0, 0, axLen], [0.22, 0.74, 0.97, 0.95]); // Z

  const half = span * 0.65;
  const yGrid = -span * 0.52;
  const steps = 6;
  const gridCol = [0.28, 0.37, 0.51, 0.24];
  for (let i = -steps; i <= steps; i++) {
    const off = (i / steps) * half;
    batch.pushLine([-half, yGrid, off], [half, yGrid, off], gridCol);
    batch.pushLine([off, yGrid, -half], [off, yGrid, half], gridCol);
  }
}

function rerender() {
  if (lastSceneContext) {
    renderScene(lastSceneContext);
  } else if (typeof window.dfDraw3D === "function") {
    window.dfDraw3D();
  }
}

function renderScene(ctx) {
  lastSceneContext = ctx;
  if (!viewer) {
    viewer = new WebGL3DViewer($("canvas3d"));
    updateRendererBadge();
  }
  if (!viewer.isReady()) return false;
  const { batch, span } = buildSceneBatch(ctx);
  return viewer.render(batch, ctx.cam, span);
}

// ---- Feature Tree Panel Controller ----

async function fetchFeatureTreeList() {
  try {
    const r = await fetch("/api/cad-feature-trees");
    if (!r.ok) return;
    const d = await r.json();
    availableTrees = Array.isArray(d.trees) ? d.trees : [];
    renderFeatureTreePanel();
  } catch {
    // non-fatal when offline or server lacks route
  }
}

async function rebuildFeatureTree(path, opts = {}) {
  const targetPath = path ?? activeTreePath;
  if (!targetPath) {
    activeTreePath = "";
    activeTreeData = null;
    suppressedSet = new Set();
    paramOverrides = {};
    previewFeatureId = null;
    renderFeatureTreePanel();
    rerender();
    return;
  }

  const btn = $("btnFtRebuild");
  if (btn) {
    btn.disabled = true;
    btn.textContent = tr("ftRebuilding");
  }
  const errEl = $("ftErrorBox");
  if (errEl) {
    errEl.classList.add("hidden");
    errEl.textContent = "";
  }

  try {
    const payload = {
      path: targetPath,
      overrides: opts.reset ? {} : paramOverrides,
      suppressed: opts.reset ? [] : Array.from(suppressedSet),
      preview_feature: opts.reset ? null : previewFeatureId,
    };
    const r = await fetch("/api/cad-feature-tree", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const d = await r.json();
    if (!r.ok) throw new Error(d.error || `HTTP ${r.status}`);

    activeTreePath = d.rel_path || targetPath;
    activeTreeData = d;
    if (Array.isArray(d.sample_feature_trees)) {
      availableTrees = d.sample_feature_trees;
    }
    suppressedSet = new Set((d.steps || []).filter((s) => s.suppressed).map((s) => s.id));
    previewFeatureId = d.active_feature === d.output_id ? null : d.active_feature;
    if (opts.reset) paramOverrides = {};
    highlightedGeoId = null;

    renderFeatureTreePanel();
    rerender();
  } catch (err) {
    if (errEl) {
      errEl.textContent = `${tr("ftLoadErr")}: ${err.message}`;
      errEl.classList.remove("hidden");
    }
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = tr("ftRebuild");
    }
  }
}

function renderFeatureTreePanel() {
  const host = $("featureTree");
  if (!host) return;
  const project = typeof window.dfGetProject === "function" ? window.dfGetProject() : null;

  const optsHtml = [
    `<option value="">${escapeHtml(tr("ftProjectOnly"))}</option>`,
    ...availableTrees.map(
      (p) =>
        `<option value="${escapeHtml(p)}" ${p === activeTreePath ? "selected" : ""}>${escapeHtml(p.split("/").pop())}</option>`
    ),
  ].join("");

  let bodyHtml = `
    <div class="ft-controls">
      <label class="ft-select-row">
        <span class="small muted">${escapeHtml(tr("ftSourceLabel"))}</span>
        <select id="selFtTree">${optsHtml}</select>
      </label>
      <div class="ft-btn-row">
        ${
          activeTreeData
            ? `<button id="btnFtRebuild" type="button" class="btn small-btn primary">${escapeHtml(tr("ftRebuild"))}</button>
               <button id="btnFtClear" type="button" class="btn small-btn">${escapeHtml(tr("ftBackProject"))}</button>`
            : availableTrees.length > 0
              ? `<button id="btnFtLoadExample" type="button" class="btn small-btn import-btn">${escapeHtml(tr("ftLoadExample"))}</button>`
              : ""
        }
      </div>
      <div id="ftErrorBox" class="field-err-msg small hidden"></div>
    </div>`;

  if (activeTreeData) {
    const v = activeTreeData.validation || {};
    const wtBadge = v.is_watertight
      ? `<span class="ft-pill-ok">${escapeHtml(tr("ftWatertightOk"))}</span>`
      : `<span class="ft-pill-warn">${escapeHtml(tr("ftWatertightBad"))}</span>`;

    bodyHtml += `
      <div class="ft-summary">
        <div class="ft-summary-head">
          <strong>${escapeHtml(activeTreeData.name)}</strong>
          ${wtBadge}
        </div>
        <div class="ft-metrics-grid small">
          <span>${escapeHtml(tr("ftTris"))}: <b>${Number(v.triangle_count || 0)}</b></span>
          <span>${escapeHtml(tr("ftVerts"))}: <b>${Number(v.vertex_count || 0)}</b></span>
          <span>${escapeHtml(tr("ftVol"))}: <b>${Number(v.signed_volume_mm3 || 0).toFixed(1)} mm³</b></span>
          <span>${escapeHtml(tr("ftArea"))}: <b>${Number(v.surface_area_mm2 || 0).toFixed(1)} mm²</b></span>
          <span>χ = <b>${Number(v.euler_characteristic ?? 0)}</b></span>
        </div>
      </div>
      <div class="tree-group">${escapeHtml(tr("ftStepsTitle"))} (${(activeTreeData.steps || []).length})</div>
      <div class="small muted ft-hint">${escapeHtml(tr("ftStepHint"))}</div>`;

    for (let idx = 0; idx < (activeTreeData.steps || []).length; idx++) {
      const st = activeTreeData.steps[idx];
      const isActive = activeTreeData.active_feature === st.id;
      const isOut = activeTreeData.output_id === st.id;
      const metricTxt = st.is_empty
        ? escapeHtml(tr("ftEmptyStep"))
        : `${st.triangle_count} Δ · ${Number(st.volume_mm3 || 0).toFixed(0)} mm³`;
      bodyHtml += `
        <div class="tree-node ft-step-row ${isActive ? "active" : ""} ${st.suppressed ? "ft-suppressed" : ""}" data-ft-step="${escapeHtml(st.id)}">
          <div class="ft-step-main">
            <span class="ft-step-idx">#${idx + 1}</span>
            <span class="ft-step-name">${escapeHtml(st.id)}${isOut ? ` <span class="ft-out-tag">${escapeHtml(tr("ftOutputTag"))}</span>` : ""}</span>
            <span class="node-tag">${escapeHtml(kindLabel(st.kind))}</span>
          </div>
          <div class="ft-step-sub">
            <span class="small muted">${st.suppressed ? escapeHtml(tr("ftSuppressedTag")) : metricTxt}</span>
            <label class="ft-sup-toggle" title="${escapeHtml(st.suppressed ? tr("ftUnsuppress") : tr("ftSuppress"))}">
              <input type="checkbox" data-ft-suppress="${escapeHtml(st.id)}" ${st.suppressed ? "checked" : ""} />
              <span class="small muted">${escapeHtml(tr("ftSuppress"))}</span>
            </label>
          </div>
        </div>`;
    }

    // Editable numeric parameter overrides
    const paramEntries = Object.entries(activeTreeData.parameters || {});
    if (paramEntries.length > 0) {
      bodyHtml += `<div class="tree-group">${escapeHtml(tr("ftParamsTitle"))} (${paramEntries.length})</div><div class="ft-params-list">`;
      for (const [k, def] of paramEntries) {
        const resolved = activeTreeData.resolved_parameters?.[k];
        const curVal = k in paramOverrides ? paramOverrides[k] : resolved ?? def.expr;
        const isDerived = typeof def.expr === "string" && /[a-zA-Z_]/.test(def.expr);
        bodyHtml += `
          <div class="param-grid ft-param-row" title="${escapeHtml(def.description || def.expr)}">
            <span class="param-name">${escapeHtml(k)}</span>
            <input type="number" step="any" data-ft-param="${escapeHtml(k)}" value="${escapeHtml(curVal)}" ${isDerived ? "disabled" : ""} />
            <span class="param-unit">${escapeHtml(def.unit || "")}</span>
          </div>`;
      }
      bodyHtml += `</div>`;
    }
  } else {
    bodyHtml += `<div class="small muted ft-hint">${escapeHtml(tr("ftNoData"))}</div>`;
    if (project?.geometry?.length) {
      bodyHtml += `<div class="tree-group">${escapeHtml(tr("ftProjectNodesTitle"))} (${project.geometry.length})</div>`;
      for (const g of project.geometry) {
        const active = highlightedGeoId === g.id ? "active" : "";
        bodyHtml += `
          <div class="tree-node ${active}" data-geo-id="${escapeHtml(g.id)}">
            <span>${escapeHtml(g.id)} <span class="muted small">(${escapeHtml(g.role)})</span></span>
            <span class="node-tag">${escapeHtml(g.shape?.kind || "")}</span>
          </div>`;
      }
    }
    if (project?.shielding_layers?.length) {
      bodyHtml += `<div class="tree-group">${escapeHtml(tr("ftShieldNodesTitle"))} (${project.shielding_layers.length})</div>`;
      project.shielding_layers.forEach((lay, i) => {
        const gid = `shield:${i}`;
        const active = highlightedGeoId === gid ? "active" : "";
        bodyHtml += `
          <div class="tree-node ${active}" data-geo-id="${gid}">
            <span>${escapeHtml(lay.material)} · ${Number(lay.thickness_mm).toFixed(1)} mm</span>
            <span class="node-tag">${lay.aperture_mm ? `Ø${lay.aperture_mm}` : "slab"}</span>
          </div>`;
      });
    }
  }

  host.innerHTML = bodyHtml;

  // Bind UI controls
  host.querySelector("#selFtTree")?.addEventListener("change", (e) => {
    rebuildFeatureTree(e.target.value, { reset: true });
  });
  host.querySelector("#btnFtRebuild")?.addEventListener("click", () => {
    rebuildFeatureTree(activeTreePath, { reset: false });
  });
  host.querySelector("#btnFtClear")?.addEventListener("click", () => {
    rebuildFeatureTree("", { reset: true });
  });
  host.querySelector("#btnFtLoadExample")?.addEventListener("click", () => {
    const first = availableTrees[0];
    if (first) rebuildFeatureTree(first, { reset: true });
  });

  host.querySelectorAll("[data-ft-step]").forEach((row) => {
    row.addEventListener("click", (e) => {
      if (e.target.closest(".ft-sup-toggle")) return;
      const sid = row.getAttribute("data-ft-step");
      if (!sid) return;
      previewFeatureId = sid === activeTreeData?.output_id ? null : sid;
      rebuildFeatureTree(activeTreePath, { reset: false });
    });
  });

  host.querySelectorAll("[data-ft-suppress]").forEach((chk) => {
    chk.addEventListener("change", (e) => {
      e.stopPropagation();
      const sid = chk.getAttribute("data-ft-suppress");
      if (!sid) return;
      if (chk.checked) suppressedSet.add(sid);
      else suppressedSet.delete(sid);
      rebuildFeatureTree(activeTreePath, { reset: false });
    });
  });

  host.querySelectorAll("[data-ft-param]").forEach((inp) => {
    inp.addEventListener("change", () => {
      const key = inp.getAttribute("data-ft-param");
      const val = parseFloat(inp.value);
      if (key && Number.isFinite(val)) {
        paramOverrides[key] = val;
      }
    });
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        const key = inp.getAttribute("data-ft-param");
        const val = parseFloat(inp.value);
        if (key && Number.isFinite(val)) {
          paramOverrides[key] = val;
        }
        rebuildFeatureTree(activeTreePath, { reset: false });
      }
    });
  });

  host.querySelectorAll("[data-geo-id]").forEach((row) => {
    row.addEventListener("click", () => {
      const gid = row.getAttribute("data-geo-id");
      highlightedGeoId = highlightedGeoId === gid ? null : gid;
      renderFeatureTreePanel();
      rerender();
    });
  });
}

function setupPanInteractions() {
  const c3d = $("canvas3d");
  if (!c3d) return;
  c3d.addEventListener("contextmenu", (e) => e.preventDefault());
  c3d.addEventListener("mousedown", (e) => {
    if (e.button === 2 || e.button === 1 || e.shiftKey) {
      panDragging = true;
      panLastX = e.clientX;
      panLastY = e.clientY;
    }
  });
  window.addEventListener("mouseup", () => {
    panDragging = false;
  });
  window.addEventListener("mousemove", (e) => {
    if (!panDragging || !viewer?.isReady()) return;
    const dx = e.clientX - panLastX;
    const dy = e.clientY - panLastY;
    panLastX = e.clientX;
    panLastY = e.clientY;
    const span = Math.max(20, 12 / Math.max(0.25, lastSceneContext?.cam?.zoom || 1));
    viewer.pan[0] -= dx * span * 0.004;
    viewer.pan[1] += dy * span * 0.004;
    rerender();
  });
}

function initCad3d() {
  viewer = new WebGL3DViewer($("canvas3d"));
  updateRendererBadge();
  setupPanInteractions();
  fetchFeatureTreeList();
  renderFeatureTreePanel();
  document.addEventListener("detforge:lang", () => {
    updateRendererBadge();
    renderFeatureTreePanel();
  });
  document.addEventListener("detforge:project", () => {
    highlightedGeoId = null;
    if (!activeTreeData) renderFeatureTreePanel();
  });
}

// Shared with the PCB 3D preview (ui/pcb/view3d.js)
export { MESH_FRAG_SRC, MESH_VERT_SRC, compileProgram, mat4LookAt, mat4Multiply, mat4Perspective };

window.dfCad3d = {
  isWebGL: () => Boolean(viewer?.isReady()),
  renderScene,
  resetPan: () => viewer?.resetPan(),
  refreshPanel: renderFeatureTreePanel,
  rebuildFeatureTree,
  hasActiveTree: () => Boolean(activeTreeData),
  getActiveTreeData: () => activeTreeData,
};

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", initCad3d);
} else {
  initCad3d();
}
