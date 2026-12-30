// Corral's mascot in motion: the same plush dog as tools/mascot/dog3d.html (shell-texture fur
// in plain WebGL2), with a pose (yaw, pitch, tilt, eyes, ears, mouth, brow, lid); `hat: true` puts a hat on him. dog(pose) draws it on
// `dogCanvas`; paws(pose) draws only the paws, for the layer in front of the rail.
const DogGL = (() => {
const DW = 1200, DH = 1400, SS = 1.5, SHELLS = 56;
// ---------- math (column-major mat4) ----------
const m4 = {
  mul(a, b) { const o = new Float32Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) { let s = 0; for (let k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k]; o[c * 4 + r] = s; } return o; },
  id() { const o = new Float32Array(16); o[0] = o[5] = o[10] = o[15] = 1; return o; },
  persp(fov, asp, n, f) { const t = 1 / Math.tan(fov / 2), o = new Float32Array(16); o[0] = t / asp; o[5] = t; o[10] = (f + n) / (n - f); o[11] = -1; o[14] = 2 * f * n / (n - f); return o; },
  look(e, c, u) {
    const z = norm(sub(e, c)), x = norm(cross(u, z)), y = cross(z, x), o = m4.id();
    o[0] = x[0]; o[4] = x[1]; o[8] = x[2]; o[1] = y[0]; o[5] = y[1]; o[9] = y[2]; o[2] = z[0]; o[6] = z[1]; o[10] = z[2];
    o[12] = -dot(x, e); o[13] = -dot(y, e); o[14] = -dot(z, e); return o;
  },
  tr(x, y, z) { const o = m4.id(); o[12] = x; o[13] = y; o[14] = z; return o; },
  sc(x, y, z) { const o = m4.id(); o[0] = x; o[5] = y; o[10] = z; return o; },
  rx(a) { const o = m4.id(), c = Math.cos(a), s = Math.sin(a); o[5] = c; o[6] = s; o[9] = -s; o[10] = c; return o; },
  ry(a) { const o = m4.id(), c = Math.cos(a), s = Math.sin(a); o[0] = c; o[2] = -s; o[8] = s; o[10] = c; return o; },
  rz(a) { const o = m4.id(), c = Math.cos(a), s = Math.sin(a); o[0] = c; o[1] = s; o[4] = -s; o[5] = c; return o; },
};
function sub(a, b) { return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]; }
function dot(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }
function cross(a, b) { return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]; }
function norm(a) { const l = Math.hypot(...a); return [a[0] / l, a[1] / l, a[2] / l]; }
function rot3(m) { return new Float32Array([m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]]); }

// ---------- meshes ----------
function sphere(seg = 160, rings = 110) {
  const p = [], n = [], idx = [];
  for (let r = 0; r <= rings; r++) { const v = r / rings, ph = v * Math.PI;
    for (let s = 0; s <= seg; s++) { const th = s / seg * 2 * Math.PI, x = Math.sin(ph) * Math.cos(th), y = Math.cos(ph), z = Math.sin(ph) * Math.sin(th); p.push(x, y, z); n.push(x, y, z); } }
  for (let r = 0; r < rings; r++) for (let s = 0; s < seg; s++) { const a = r * (seg + 1) + s, b = a + seg + 1; idx.push(a, b, a + 1, b, b + 1, a + 1); }
  return { p, n, idx };
}
function torus(R, rr, seg = 180, tube = 40) {
  const p = [], n = [], idx = [];
  for (let i = 0; i <= seg; i++) { const u = i / seg * 2 * Math.PI, cu = Math.cos(u), su = Math.sin(u);
    for (let j = 0; j <= tube; j++) { const v = j / tube * 2 * Math.PI, cv = Math.cos(v), sv = Math.sin(v);
      const nx = cv * cu, ny = sv, nz = cv * su; p.push(R * cu + rr * nx, rr * ny, R * su + rr * nz); n.push(nx, ny, nz); } }
  for (let i = 0; i < seg; i++) for (let j = 0; j < tube; j++) { const a = i * (tube + 1) + j, b = a + tube + 1; idx.push(a, b, a + 1, b, b + 1, a + 1); }
  return { p, n, idx };
}

function drop() {
  const m = sphere(120, 80);
  for (let i = 0; i < m.p.length; i += 3) { const y = m.p[i + 1], k = y < 0 ? Math.max(0.04, 1 + y * 0.92) : 1; m.p[i] *= k; m.p[i + 2] *= k; }
  const n = new Array(m.p.length).fill(0);
  for (let i = 0; i < m.idx.length; i += 3) {
    const [a, b, c] = [m.idx[i] * 3, m.idx[i + 1] * 3, m.idx[i + 2] * 3];
    const pa = m.p.slice(a, a + 3), pb = m.p.slice(b, b + 3), pc = m.p.slice(c, c + 3);
    const f = cross(sub(pb, pa), sub(pc, pa));
    for (const v of [a, b, c]) { n[v] -= f[0]; n[v + 1] -= f[1]; n[v + 2] -= f[2]; }
  }
  for (let i = 0; i < n.length; i += 3) { const l = Math.hypot(n[i], n[i + 1], n[i + 2]) || 1; n[i] /= l; n[i + 1] /= l; n[i + 2] /= l; }
  m.n = n; return m;
}
// ---------- GL ----------
const glc = document.createElement('canvas'); glc.width = DW * SS; glc.height = DH * SS;
const gl = glc.getContext('webgl2', { antialias: true, premultipliedAlpha: true, alpha: true, preserveDrawingBuffer: true });
const VS = `#version 300 es
in vec3 aP; in vec3 aN;
uniform mat4 uPV, uM; uniform mat3 uR; uniform vec3 uS; uniform float uT, uLen;
out vec3 vQ; out vec3 vN; out vec3 vW;
void main(){
  vec3 n = normalize(uR * (aN / uS));
  vec4 w = uM * vec4(aP, 1.0);
  w.xyz += n * uT * uLen;
  w.y -= uT * uT * uLen * 0.35;
  vQ = aP * uS; vN = n; vW = w.xyz;
  gl_Position = uPV * w;
}`;
const FS = `#version 300 es
precision highp float;
in vec3 vQ; in vec3 vN; in vec3 vW;
uniform float uT, uDensity; uniform vec3 uColor, uEye, uRim; uniform int uMode;
out vec4 o;
float h1(vec3 p){ p = fract(p * vec3(0.1031, 0.1030, 0.0973)); p += dot(p, p.yxz + 33.33); return fract((p.x + p.y) * p.z); }
void main(){
  vec3 n = normalize(vN);
  vec3 V = normalize(uEye - vW);
  vec3 L = normalize(vec3(-0.55, 0.85, 0.75));
  vec3 L2 = normalize(vec3(0.8, 0.3, -0.6));
  if (uMode == 1) {
    float diff = max(dot(n, L), 0.0);
    vec3 Hh = normalize(L + V);
    float sp = pow(max(dot(n, Hh), 0.0), 90.0);
    float sp2 = pow(max(dot(n, normalize(normalize(vec3(0.6,0.2,0.9)) + V)), 0.0), 200.0);
    float fr = pow(1.0 - max(dot(n, V), 0.0), 3.0);
    vec3 c = uColor * (0.25 + 0.6 * diff) + vec3(1.0) * (sp * 1.3 + sp2 * 0.5) + fr * 0.12;
    o = vec4(c, 1.0); return;
  }
  float strand = 1.0, hsh = 0.5;
  if (uT > 0.0) {
    vec3 g = vQ * uDensity;
    vec3 c = floor(g); vec3 f = fract(g) - 0.5;
    vec3 j = vec3(h1(c), h1(c + 17.0), h1(c + 41.0)) - 0.5;
    vec3 bend = normalize(vec3(h1(c + 23.0), h1(c + 29.0), h1(c + 31.0)) - 0.5);
    bend -= dot(bend, n) * n;
    vec3 d = f - j * 0.5 - bend * uT * uT * 0.55;
    d -= dot(d, n) * n;
    float h = 0.45 + 0.55 * h1(c + 5.0);
    hsh = h1(c + 9.0);
    if (uT > h) discard;
    float tl = uT / h;
    if (length(d) > 0.78 * (1.0 - tl * 0.7)) discard;
  }
  float wrap = max(dot(n, L) * 0.6 + 0.4, 0.0);
  float back = max(dot(n, L2), 0.0);
  float ao = mix(0.42, 1.0, pow(uT, 0.6));
  float rim = pow(1.0 - max(dot(n, V), 0.0), 2.5);
  vec3 base = uColor * (0.88 + 0.24 * hsh);
  vec3 c = base * (0.30 + 0.85 * wrap * wrap) * ao;
  c += base * back * 0.18 * ao;
  c += rim * uT * 0.5 * (base + 0.3);
  c += uRim * pow(1.0 - max(dot(n, V), 0.0), 1.6) * (0.35 + 0.65 * uT) * (0.35 + 0.65 * max(n.y * 0.6 + abs(n.x), 0.0));
  c = mix(c, c * 1.1 + 0.02, uT * 0.5);
  o = vec4(c, 1.0);
}`;
function sh(t, s) { const x = gl.createShader(t); gl.shaderSource(x, s); gl.compileShader(x); if (!gl.getShaderParameter(x, gl.COMPILE_STATUS)) throw gl.getShaderInfoLog(x); return x; }
const prog = gl.createProgram(); gl.attachShader(prog, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(prog, sh(gl.FRAGMENT_SHADER, FS)); gl.linkProgram(prog);
if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw gl.getProgramInfoLog(prog);
gl.useProgram(prog);
const U = {}; for (const k of ['uPV', 'uM', 'uR', 'uS', 'uT', 'uLen', 'uDensity', 'uColor', 'uEye', 'uMode', 'uRim']) U[k] = gl.getUniformLocation(prog, k);
function upload(m) {
  const vao = gl.createVertexArray(); gl.bindVertexArray(vao);
  for (const [loc, data] of [[0, m.p], [1, m.n]]) { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 3, gl.FLOAT, false, 0, 0); }
  const ib = gl.createBuffer(); gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ib); gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(m.idx), gl.STATIC_DRAW);
  return { vao, count: m.idx.length };
}
gl.bindAttribLocation(prog, 0, 'aP'); gl.bindAttribLocation(prog, 1, 'aN'); gl.linkProgram(prog); gl.useProgram(prog);
for (const k in U) U[k] = gl.getUniformLocation(prog, k);
const _ = 0;
const SPH = upload(sphere()), TOR = upload(torus(1, 0.12)), DROP = upload(drop());


// A hat's brim: a disc whose sides curl up. A crown: a dome pinched along the top.
function brimMesh(seg = 140, rings = 26) {
  const p = [], n = [], idx = [];
  const at = (r, th) => { const x = Math.cos(th) * r, z = Math.sin(th) * r; return [x * 1.12, 0.40 * r * r * r * x * x - 0.10 * r * r * z * z * Math.sign(z) * 1.0 - 0.02 * r, z * 1.0]; };
  for (let i = 0; i <= rings; i++) for (let j = 0; j <= seg; j++) {
    const r = 0.45 + 0.55 * i / rings, th = j / seg * 2 * Math.PI, a = at(r, th), b = at(r + 0.01, th), c = at(r, th + 0.01);
    let m = norm(cross(sub(c, a), sub(b, a))); if (m[1] < 0) m = m.map((v) => -v);
    p.push(...a); n.push(...m);
  }
  for (let i = 0; i < rings; i++) for (let j = 0; j < seg; j++) { const a = i * (seg + 1) + j, b = a + seg + 1; idx.push(a, b, a + 1, b, b + 1, a + 1); }
  return { p, n, idx };
}
function crownMesh() {
  const m = sphere(130, 90);
  for (let i = 0; i < m.p.length; i += 3) {
    let [x, y, z] = [m.p[i], m.p[i + 1], m.p[i + 2]];
    const up = Math.max(y, 0), sq = 1 / Math.pow(Math.pow(Math.hypot(x, z), 4) + Math.pow(Math.abs(y), 4) + 1e-6, 0.25);
    x *= 1 + (sq - 1) * 0.8; y *= 1 + (sq - 1) * 0.8; z *= 1 + (sq - 1) * 0.8;
    const taper = 1 - 0.16 * Math.max(y, 0); x *= taper; z *= taper;
    y -= 0.42 * Math.exp(-x * x / 0.05) * Math.pow(up, 2) * (0.7 + 0.3 * z);
    const pinch = 1 - 0.28 * Math.pow(up, 2) * Math.max(z, 0); x *= pinch;
    m.p[i] = x; m.p[i + 1] = y; m.p[i + 2] = z;
  }
  const n = new Array(m.p.length).fill(0);
  for (let i = 0; i < m.idx.length; i += 3) {
    const [a, b, c] = [m.idx[i] * 3, m.idx[i + 1] * 3, m.idx[i + 2] * 3];
    const f = cross(sub(m.p.slice(b, b + 3), m.p.slice(a, a + 3)), sub(m.p.slice(c, c + 3), m.p.slice(a, a + 3)));
    for (const v of [a, b, c]) { n[v] -= f[0]; n[v + 1] -= f[1]; n[v + 2] -= f[2]; }
  }
  for (let i = 0; i < n.length; i += 3) { const l = Math.hypot(n[i], n[i + 1], n[i + 2]) || 1; n[i] /= l; n[i + 1] /= l; n[i + 2] /= l; }
  m.n = n; return m;
}
const BRIM = upload(brimMesh()), CROWN = upload(crownMesh());

const eye = [0.0, 0.35, 5.0], target = [0, -0.12, 0], DEG = Math.PI / 180;
const FOV = 2 * Math.atan(Math.tan(15 * DEG) * DH / 900);
const PV = m4.mul(m4.persp(FOV, DW / DH, 0.1, 50), m4.look(eye, target, [0, 1, 0]));
const TAN = [0.92, 0.53, 0.24], DARK = [0.52, 0.22, 0.07], CREAM = [0.97, 0.93, 0.86], BLACK = [0.03, 0.03, 0.035], VIOLET = [0.50, 0.33, 0.95], FELT = [0.90, 0.78, 0.56], TONGUE = [0.80, 0.36, 0.70];
const EDGE = -0.95, WALLZ = 1.02, PAWX = 0.66;

function render(parts, rim) {
  gl.viewport(0, 0, DW * SS, DH * SS);
  gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT); gl.enable(gl.DEPTH_TEST);
  gl.uniformMatrix4fv(U.uPV, false, PV); gl.uniform3fv(U.uEye, eye); gl.uniform3fv(U.uRim, rim);
  for (const [mesh, t, r, s, col, len, dens, mode, parent] of parts) {
    const RR = m4.mul(m4.mul(m4.rz(r[2] * DEG), m4.ry(r[1] * DEG)), m4.rx(r[0] * DEG)), R = m4.mul(parent, RR);
    const M = m4.mul(m4.mul(parent, m4.tr(...t)), m4.mul(RR, m4.sc(...s)));
    gl.uniformMatrix4fv(U.uM, false, M); gl.uniformMatrix3fv(U.uR, false, rot3(R)); gl.uniform3fv(U.uS, s);
    gl.uniform3fv(U.uColor, col); gl.uniform1f(U.uLen, len); gl.uniform1f(U.uDensity, dens); gl.uniform1i(U.uMode, mode);
    gl.bindVertexArray(mesh.vao);
    const n = mode === 1 || len === 0 ? 1 : SHELLS;
    for (let i = 0; i < n; i++) { gl.uniform1f(U.uT, n === 1 ? 0 : i / (n - 1)); gl.drawElements(gl.TRIANGLES, mesh.count, gl.UNSIGNED_INT, 0); }
  }
  gl.finish();
}
// eyes: 1 open, 0 closed; one value per eye. ears: how far they lift (deg). hatLift: units above the head.
function head({ yaw = 0, pitch = 0, tilt = 0, eyes = [1, 1], ears = 0, hatLift = 0, hatTilt = -7, hat: worn = false, mouth = 0, brow = 0, lid = 0, rim = [0.26, 0.15, 0.62] } = {}) {
  const h = m4.mul(m4.tr(0, 0, 0), m4.mul(m4.rz(tilt * DEG), m4.mul(m4.ry(yaw * DEG), m4.rx(pitch * DEG))));
  const hat = m4.mul(h, m4.mul(m4.tr(0, 0.66 + hatLift, -0.06), m4.mul(m4.rz(hatTilt * DEG), m4.rx(-9 * DEG))));
  const eyeAt = (x, o) => o > 0.25 ? [SPH, [x, 0.07, 0.86], [0, 0, 0], [0.115, 0.125 * o, 0.09], BLACK, 0, 0, 1, h] : [SPH, [x, 0.04, 0.84], [0, 0, x < 0 ? -8 : 8], [0.125, 0.026, 0.08], BLACK, 0, 0, 1, h];
  const I = m4.id(), jaw = 0.012 + 0.105 * mouth, my = -0.415 - 0.035 * mouth;
  render([
    [SPH, [0, -1.52, -0.22], [0, 0, 0], [0.80, 0.86, 0.58], TAN, 0.08, 185, 0, I],
    [SPH, [0, -1.44, 0.10], [0, 0, 0], [0.46, 0.62, 0.36], CREAM, 0.075, 185, 0, I],
    [SPH, [-0.88, 0.12, 0.08], [10, -28, -24 - ears], [0.30, 0.6, 0.19], DARK, 0.07, 185, 0, h],
    [SPH, [0.88, 0.12, 0.08], [10, 28, 24 + ears], [0.30, 0.6, 0.19], DARK, 0.07, 185, 0, h],
    [SPH, [0, 0, 0], [0, 0, 0], [1.0, 0.93, 0.88], TAN, 0.08, 185, 0, h],
    [SPH, [0, 0.42, 0.64], [-30, 0, 0], [0.12, 0.4, 0.2], CREAM, 0.065, 185, 0, h],
    [SPH, [0, -0.29, 0.58], [0, 0, 0], [0.52, 0.37, 0.4], CREAM, 0.065, 185, 0, h],
    eyeAt(-0.32, eyes[0]), eyeAt(0.32, eyes[1]),
    [SPH, [0, -0.15, 0.97], [0, 0, 0], [0.13, 0.09, 0.085], BLACK, 0, 0, 1, h],
    // the mouth is only there while he talks
    ...(mouth > 0.06 ? [[SPH, [0, my, 0.945], [0, 0, 0], [0.085 + 0.06 * mouth, jaw, 0.095], BLACK, 0, 0, 1, h]] : []),
    ...(mouth > 0.12 ? [[SPH, [0, my - jaw * 0.52, 0.985], [0, 0, 0], [0.078, jaw * 0.46, 0.055], TONGUE, 0, 0, 1, h]] : []),
    ...[-1, 1].map((s) => [SPH, [s * 0.325, 0.272 - 0.050 * Math.max(0, brow), 0.80], [-14, s * 18, s * 24 * brow], [0.175, 0.050, 0.075], DARK, 0.038, 200, 0, h]),
    ...(lid > 0.02 ? [-1, 1].map((s, i) => eyes[i] > 0.25 ? [SPH, [s * 0.32, 0.258 - 0.25 * lid, 0.866], [0, 0, s * 9 * brow], [0.142, 0.066, 0.096], TAN, 0.022, 220, 0, h] : null).filter(Boolean) : []),
    [TOR, [0, -0.64, 0.03], [6, 0, 0], [0.74, 0.55, 0.67], VIOLET, 0.016, 220, 0, h],
    [DROP, [0, -0.83, 0.64], [-24, 0, 0], [0.27, 0.22, 0.06], VIOLET, 0.014, 220, 0, h],
    ...(worn ? [
    [BRIM, [0, 0, 0], [0, 0, 0], [1.28, 1.0, 1.12], FELT, 0.03, 260, 0, hat],
    [CROWN, [0, 0.24, 0], [0, 0, 0], [0.60, 0.46, 0.58], FELT, 0.022, 260, 0, hat],
    [TOR, [0, 0.07, 0], [0, 0, 0], [0.655, 0.75, 0.635], VIOLET, 0.012, 260, 0, hat],
    ] : []),
  ], rim);
  return glc;
}
function paws({ up = 1, tap = 0, rim = [0.26, 0.15, 0.62] } = {}) {
  const I = m4.id(), parts = [];
  for (const s of [-1, 1]) {
    const x = s * PAWX, y = EDGE - (1 - up) * 0.5 + (s > 0 ? tap : 0);
    parts.push([SPH, [x, y + 0.1, WALLZ - 0.02], [4, 0, 0], [0.235, 0.115, 0.25], CREAM, 0.06, 185, 0, I],
      ...[-1, 0, 1].map((k) => [SPH, [x + k * 0.115, y + 0.035 - Math.abs(k) * 0.012, WALLZ + 0.17 - Math.abs(k) * 0.035], [0, 0, 0], [0.08, 0.085, 0.08], CREAM, 0.05, 185, 0, I]));
  }
  render(parts, rim);
  return glc;
}
function proj(p) { const o = [0, 0, 0, 0]; for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) o[r] += PV[k * 4 + r] * (k < 3 ? p[k] : 1); return [(o[0] / o[3] * 0.5 + 0.5) * DW, (0.5 - o[1] / o[3] * 0.5) * DH]; }
return { head, paws, canvas: glc, W: DW, H: DH, edge: proj([0, EDGE, WALLZ]), centre: proj([0, 0, 0]) };
})();
