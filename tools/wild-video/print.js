// The look: a woodcut print in two inks. Scenes draw on plain 2D canvases where the channels are
// inks, not colours: red = bone ink, green = violet ink, blue = heat (light added on top). The
// shader turns them into a print: carved lines for the half tones, rough edges, worn ink, the
// violet plate a little off register. The dog goes between the back and the front layer, in his
// own colours: the only real thing in a printed world.
const W = 1920, H = 1080;
const Print = (() => {
  const c = document.createElement('canvas'); c.width = W; c.height = H;
  const gl = c.getContext('webgl2', { preserveDrawingBuffer: true, antialias: false });
  const VS = `#version 300 es
in vec2 p; out vec2 uv; void main(){ uv = p * .5 + .5; gl_Position = vec4(p, 0., 1.); }`;
  const FS = `#version 300 es
precision highp float; in vec2 uv; out vec4 o;
uniform sampler2D A, D, F, P; uniform float uB, uT, uFlash, uHeat, uGrain; uniform vec2 uShake; uniform vec4 uC0, uC1, uC2, uC3;
float h(vec2 p){ vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
float n(vec2 p){ vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f); return mix(mix(h(i), h(i + vec2(1, 0)), f.x), mix(h(i + vec2(0, 1)), h(i + vec2(1, 1)), f.x), f.y); }
float fbm(vec2 p){ float s = 0., a = .5; for (int i = 0; i < 4; i++) { s += a * n(p); p = p * 2.03 + 17.; a *= .5; } return s; }
const vec3 NIGHT = vec3(.070, .052, .098), BONE = vec3(.925, .855, .730), VIO = vec3(.475, .290, .945);
float ink(float c, vec2 px, float off){
  float w = fbm(px * .006 + off) * 26. + n(px * .05 + off) * 2.5;
  float pat = .5 + .5 * sin((px.y + px.x * .10 + w) * 6.2832 / 10.);
  return smoothstep(-.10, .10, c - mix(.10, .90, pat));
}
vec3 plates(vec3 col, vec3 bv, vec2 px, float calm){
  float worn = smoothstep(.56, .74, fbm(px * .012 + 5.)) * smoothstep(.50, .78, n(px * .42 + uB * 3.1));
  worn *= 1. - calm; float specks = (1. - calm) * step(.9935, h(floor(px * .5) + 3.)) * .7;
  float b = ink(bv.r, px, uB), v = ink(bv.g, px + 40., uB + 9.);
  b *= 1. - clamp(worn * .60 + specks, 0., 1.);
  v *= 1. - clamp(worn * .45 + specks, 0., 1.);
  col = mix(col, VIO * (.93 + .14 * n(px * .3)), v);
  col = mix(col, BONE * (.95 + .08 * n(px * .25)), b);
  return col;
}
// Small print is cut with care: inside these boxes the edges are rough only a little.
float inBox(vec2 p, vec4 b){ vec2 d = max(b.xy - p, p - b.xy - b.zw); return 1. - smoothstep(0., 14., max(d.x, d.y)); }
vec4 tx(sampler2D s, vec2 u){ return texture(s, clamp(u, .0005, .9995)); }
void main(){
  vec2 px = vec2(uv.x, 1. - uv.y) * vec2(${W}., ${H}.);
  vec2 rough = vec2(n(px * .16 + uB * 7.) - .5, n(px * .16 + 60. + uB * 7.) - .5) * 5.2 + vec2(n(px * .03 + uB) - .5, n(px * .03 + 30. + uB) - .5) * 5.;
  float calm = max(max(inBox(px, uC0), inBox(px, uC1)), max(inBox(px, uC2), inBox(px, uC3))); rough *= mix(1., .24, calm);
  vec2 q = (px + uShake + rough) / vec2(${W}., ${H}.), g = (px + uShake + rough * .8 + vec2(4., -3.) * (1. - calm)) / vec2(${W}., ${H}.), s = (px + uShake) / vec2(${W}., ${H}.);
  vec3 a = tx(A, q).rgb; a.g = tx(A, g).g;
  vec3 col = NIGHT * (.88 + .30 * fbm(px * .01)) + vec3(.02) * step(.996, h(floor(px * .4)));
  col = plates(col, a, px, calm);
  float heat = tx(A, s).b;
  vec4 d = tx(D, s); col = mix(col, d.rgb / max(d.a, .001), d.a);
  vec4 f = tx(F, q); vec3 fb = f.rgb / max(f.a, .001); vec4 fg = tx(F, g); fb.g = mix(fb.g, fg.g / max(fg.a, .001), step(.5, fg.a));
  float fa = smoothstep(.35, .65, f.a);
  vec3 fc = plates(NIGHT * (.88 + .30 * fbm(px * .01)), fb, px, calm);
  col = mix(col, fc, fa); heat = heat * (1. - d.a * .9) * (1. - fa) + tx(F, s).b;
  vec4 w = tx(P, s); col = mix(col, w.rgb / max(w.a, .001), w.a); heat *= 1. - w.a * .9;
  col += vec3(.42, .22, 1.) * heat * 1.05 + vec3(1., .86, 1.) * smoothstep(.62, 1., heat) * .9;
  vec2 m = uv - .5; col *= 1. - dot(m, m) * .62;
  col = mix(col, vec3(.93, .87, 1.), uFlash);
  col += (h(px + uT * 91.7) - .5) * .022 * uGrain;
  o = vec4(clamp(col, 0., 1.), 1.);
}`;
  const sh = (t, s) => { const x = gl.createShader(t); gl.shaderSource(x, s); gl.compileShader(x); if (!gl.getShaderParameter(x, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(x)); return x; };
  const pr = gl.createProgram(); gl.attachShader(pr, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(pr, sh(gl.FRAGMENT_SHADER, FS)); gl.linkProgram(pr); gl.useProgram(pr);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(gl.getAttribLocation(pr, 'p'), 2, gl.FLOAT, false, 0, 0);
  const u = (k) => gl.getUniformLocation(pr, k), names = ['A', 'D', 'F', 'P'];
  const tex = names.map((k, i) => { const t = gl.createTexture(); gl.activeTexture(gl.TEXTURE0 + i); gl.bindTexture(gl.TEXTURE_2D, t); for (const [a, b] of [[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE], [gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR]]) gl.texParameteri(gl.TEXTURE_2D, a, b); gl.uniform1i(u(k), i); return t; });
  gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
  function draw(layers, { t, boil, flash = 0, shake = [0, 0], grain = 1, calm = [] }) {
    layers.forEach((l, i) => { gl.activeTexture(gl.TEXTURE0 + i); gl.bindTexture(gl.TEXTURE_2D, tex[i]); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, l); });
    gl.uniform1f(u('uT'), t); gl.uniform1f(u('uB'), boil); gl.uniform1f(u('uFlash'), flash); gl.uniform1f(u('uGrain'), grain); gl.uniform2f(u('uShake'), ...shake); [0, 1, 2, 3].forEach((i) => gl.uniform4f(u('uC' + i), ...(calm[i] || [-999, -999, 1, 1])));
    gl.viewport(0, 0, W, H); gl.drawArrays(gl.TRIANGLES, 0, 3); gl.finish();
  }
  return { canvas: c, draw };
})();

// ---- numbers ----
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x)), mix = (a, b, k) => a + (b - a) * k;
const seg = (t, a, b) => clamp((t - a) / (b - a)), smooth = (x) => x * x * (3 - 2 * x);
const outC = (x) => 1 - Math.pow(1 - x, 3), inC = (x) => x * x * x, outB = (x) => 1 + 2.4 * Math.pow(x - 1, 3) + 1.4 * Math.pow(x - 1, 2);
const rnd = (s) => { const x = Math.sin(s * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };
const TAU = Math.PI * 2;

// ---- inks ----
const BONE = '#ff0000', VIO = '#00ff00', INK = '#000000', bone = (k) => `rgb(${Math.round(255 * k)},0,0)`, vio = (k) => `rgb(0,${Math.round(255 * k)},0)`;

// ---- wood type: every line is stretched to its measure, as in an old poster ----
const FACE = 'Londrina', MONO = 'JBMono';
function cap(c, face) { c.font = `200px ${face}`; return c.measureText('H').actualBoundingBoxAscent / 200; }
// The letters of `s` justified in [x, x+w] with capitals `h` high on `base`: [{ch, x, w}] and the scale.
function setLine(c, s, x, base, w, h) {
  const size = h / cap(c, FACE); c.font = `${size}px ${FACE}`;
  // never stretched past its own shape; a line whose box is centred (on the page, or on 0) stays centred
  const total = c.measureText(s).width, k = w ? Math.min(w / total, 1.14) : 1, mid = x + w / 2, out = []; if (w && [960, 770, 0].some((m) => Math.abs(mid - m) < 1)) x = mid - total * k / 2;
  for (let i = 0; i < s.length; i++) { const a = c.measureText(s.slice(0, i)).width, b = c.measureText(s.slice(0, i + 1)).width; out.push({ ch: s[i], x: x + a * k, w: (b - a) * k, i }); }
  return { size, k, out, base, h };
}
// each(letter) → {dx, dy, rot, sx, sy, skew, a} moves one letter; `edge` cuts it out of what is behind.
function type(c, s, x, base, w, h, { fill = BONE, edge = 0, edgeFill = INK, each } = {}) {
  const L = setLine(c, s, x, base, w, h);
  for (const pass of edge ? [0, 1] : [1]) for (const g of L.out) {
    if (g.ch === ' ') continue;
    const m = each ? each(g) : {}; if (m === null || m.hide) continue;
    c.save(); c.translate(g.x + g.w / 2 + (m.dx || 0), base - h / 2 + (m.dy || 0)); c.rotate(m.rot || 0); c.transform(1, 0, m.skew || 0, 1, 0, 0); c.scale(m.sx ?? 1, m.sy ?? 1);
    c.scale(L.k, 1); c.font = `${L.size}px ${FACE}`; c.textAlign = 'center'; c.textBaseline = 'alphabetic';
    if (pass === 0) { c.strokeStyle = edgeFill; c.lineWidth = edge * 2; c.lineJoin = 'round'; c.strokeText(g.ch, 0, h / 2); } else { c.fillStyle = m.fill || fill; c.fillText(g.ch, 0, h / 2); }
    c.restore();
  }
  return L;
}
function mono(c, s, x, y, size, { fill = BONE, align = 'left', weight = 700 } = {}) { c.font = `${weight} ${size}px ${MONO}`; c.textAlign = align; c.textBaseline = 'alphabetic'; c.fillStyle = fill; c.fillText(s, x, y); return c.measureText(s).width; }

// ---- things ----
function plank(c, x, y, w, h, seed, { wood = BONE, grain = INK, out = 9 } = {}) {
  c.save(); const v = h > w; c.fillStyle = INK; c.fillRect(x - out, y - out, w + out * 2, h + out * 2);
  c.fillStyle = wood; c.fillRect(x, y, w, h); c.beginPath(); c.rect(x, y, w, h); c.clip();
  const len = v ? h : w, wide = v ? w : h, rows = Math.max(2, Math.round(wide / 15)); c.strokeStyle = grain; c.lineCap = 'round';
  const kn = rnd(seed) * len, kc = (0.3 + 0.4 * rnd(seed + 1)) * wide;
  for (let i = 0; i < rows; i++) {
    const o = (i + 0.5) / rows * wide; let from = rnd(seed + i * 3.3) * len * 0.25 - 20;
    while (from < len) { const to = from + (0.15 + 0.5 * rnd(seed + from + i)) * len; c.lineWidth = 2 + 3 * rnd(seed + from * 1.7 + i); c.beginPath();
      for (let a = from; a <= to; a += 12) { const near = Math.exp(-Math.pow((a - kn) / 46, 2)), side = Math.sign(o - kc) || 1, b = o + side * near * 13 + Math.sin(a * 0.012 + i + seed) * 2.5; v ? c.lineTo(x + b, y + a) : c.lineTo(x + a, y + b); } c.stroke(); from = to + 14 + 50 * rnd(seed + to); }
  }
  c.fillStyle = grain; c.beginPath(); v ? c.ellipse(x + kc, y + kn, 7, 15, 0, 0, TAU) : c.ellipse(x + kn, y + kc, 15, 7, 0, 0, TAU); c.fill(); c.restore();
}
function post(c, x, y, h, seed, w = 62, o = {}) {
  plank(c, x - w / 2, y + 30, w, h, seed, o); c.save();
  c.fillStyle = INK; c.beginPath(); c.moveTo(x - w / 2 - 9, y + 34); c.lineTo(x - w / 4 - 4, y - 9); c.lineTo(x + w / 4 + 6, y - 2); c.lineTo(x + w / 2 + 9, y + 34); c.fill();
  c.fillStyle = o.wood || BONE; c.beginPath(); c.moveTo(x - w / 2, y + 34); c.lineTo(x - w / 4, y + 2); c.lineTo(x + w / 4 + 2, y + 9); c.lineTo(x + w / 2, y + 34); c.fill(); c.restore();
}
function nails(c, x, y) { c.fillStyle = INK; for (const [a, b] of [[-14, -9], [14, 9]]) { c.beginPath(); c.arc(x + a, y + b, 5, 0, TAU); c.fill(); } }
function puff(c, x, y, r, seed, { fill = bone(0.42), line = BONE } = {}) {
  if (r < 2) return; c.save(); c.translate(x, y); c.rotate(seed * 5);
  const lobes = 7; c.beginPath(); for (let i = 0; i <= 70; i++) { const a = i / 70 * TAU, q = r * (0.84 + 0.16 * Math.abs(Math.sin(a * lobes / 2 + seed * 9))); c.lineTo(Math.cos(a) * q, Math.sin(a) * q); } c.closePath();
  c.fillStyle = fill; c.fill(); c.strokeStyle = line; c.lineWidth = Math.max(2.5, r * 0.09); c.stroke();
  c.lineWidth = Math.max(2, r * 0.06); c.beginPath(); c.arc(r * 0.1, r * 0.05, r * 0.45, 0.4, 2.6); c.stroke(); c.restore();
}
// The agent: a sheep whose head is a terminal and whose face is a prompt. It faces left; `run` is
// its gait in turns and `wool` how much it has left (1 all, 0 shorn). `black` is the black sheep.
function fleece(c, rx, ry, n, puffy) {
  const at = (a, k) => [Math.cos(a) * rx * k, Math.sin(a) * ry * k]; c.beginPath(); c.moveTo(...at(0, 1));
  for (let i = 0; i < n; i++) c.quadraticCurveTo(...at((i + 0.5) / n * TAU, 1 + puffy), ...at((i + 1) / n * TAU, 1)); c.closePath();
}
function sheep(c, x, y, s, { run = 0, gait = 1, wool = 1, coat = BONE, black = false, face = '>_', flip = false, look = 0, squash = 0, rot = 0, nod = 0, neck = null, say = 0 } = {}) {
  nod -= say * 0.42;   // it lifts its head to bleat
  c.save(); c.translate(x, y); if (flip) c.scale(-1, 1); c.scale(s, s); c.lineCap = c.lineJoin = 'round';
  const g = run * TAU, up = Math.abs(Math.sin(g)) * 32 * gait, fill = black ? INK : coat;
  // every part: a wide ink edge, then (for the black sheep) a bone line, then the part
  const coatPart = (path) => { path(); c.strokeStyle = INK; c.lineWidth = black ? 34 : 22; c.stroke(); if (black) { c.strokeStyle = BONE; c.lineWidth = 16; c.stroke(); } c.fillStyle = fill; c.fill(); };
  for (const pass of black ? [0, 1, 2] : [0, 2]) for (const [lx, ph] of [[-34, 0], [-6, 2.6], [58, 1.3], [86, 3.9]]) {
    const a = Math.sin(g + ph) * 0.8 * gait, kx = lx - Math.sin(a) * 30, ky = -34 - up * 0.5, fx = kx - Math.sin(a * 1.4) * 24, fy = Math.min(0, ky + 34 * Math.cos(a) - Math.max(0, Math.cos(g + ph)) * 16 * gait);
    c.strokeStyle = [INK, BONE, fill][pass]; c.lineWidth = [black ? 42 : 34, 25, black ? 10 : 15][pass]; c.beginPath(); c.moveTo(lx, -74 - up); c.lineTo(kx, ky - 6); c.lineTo(fx, fy - 8); c.stroke();
  }
  c.translate(0, -56 - up); c.rotate(rot + Math.sin(g + 0.6) * 0.06 * gait); c.scale(1 + squash * 0.16, 1 - squash * 0.14);
  const rx = mix(84, 118, wool), ry = mix(46, 86, wool), cy = -ry * 0.92, puffy = mix(0.05, 0.36, wool);
  c.save(); c.translate(26 + rx + 6, cy - 12 + Math.sin(g * 2) * 6 * gait); coatPart(() => fleece(c, mix(9, 23, wool), mix(9, 21, wool), 6, 0.4)); c.restore();
  c.save(); c.translate(26, cy); c.rotate(0.12); coatPart(() => fleece(c, rx, ry, 11, puffy));
  c.strokeStyle = black ? BONE : INK; c.lineWidth = 6; if (wool > 0.15) for (const [ux, uy, r] of [[0.02, -0.5, 17], [0.48, -0.36, 15], [0.62, 0.22, 16], [0.2, 0.12, 18], [0.36, 0.66, 13], [-0.16, 0.6, 14]]) { c.beginPath(); c.arc(ux * rx, uy * ry, r * mix(0.5, 1, wool), 0.5, 3.9); c.stroke(); }
  else { c.lineWidth = 5; for (const u of [-0.1, 0.25, 0.6]) { c.beginPath(); c.moveTo(u * rx, -16); c.lineTo(u * rx + 9, 6); c.stroke(); } } c.restore();
  if (neck) { c.save(); neck(c); c.restore(); }   // what goes round the neck: over the body, under the head
  // the head
  c.translate(-84, cy - 26 + nod * 40 + Math.sin(g + 1.4) * 7 * gait); c.rotate(nod * -0.35);
  const screen = black ? VIO : INK, glyph = black ? INK : BONE;
  for (const [grow, col] of [[24, INK], [10, BONE], [0, screen]]) {
    c.fillStyle = c.strokeStyle = col; c.lineWidth = grow * 2;
    for (const q of [-1, 1]) { c.save(); c.translate(q * 82, -20); c.rotate(q * (0.42 + Math.sin(g * 1 + q) * 0.22 * gait)); c.beginPath(); c.ellipse(q * 14, 0, 30, 13, 0, 0, TAU); c.fill(); if (grow) c.stroke(); c.restore(); }
    c.beginPath(); c.roundRect(-78, -60, 156, 122, 34); c.fill(); if (grow) c.stroke();
  }
  c.save(); if (flip) c.scale(-1, 1); c.font = `700 86px ${MONO}`; c.textAlign = 'center'; c.textBaseline = 'middle'; c.fillStyle = glyph; if (say > 0.05) { c.save(); c.translate(0, -17 * Math.min(1, say * 2)); c.scale(0.86, 0.86); } c.fillText(face, look * (flip ? 1 : -1) * -12, 4); if (say > 0.05) { c.restore(); c.beginPath(); c.ellipse(0, 36, 17 + 5 * say, 3 + 15 * say, 0, 0, TAU); c.fill(); } c.restore();
  if (wool > 0.1) { c.translate(4, -66); coatPart(() => fleece(c, 50 * mix(0.4, 1, wool), 22 * mix(0.4, 1, wool), 7, 0.42)); if (black) { c.strokeStyle = BONE; c.lineWidth = 5; for (const q of [-22, 4, 28]) { c.beginPath(); c.arc(q, 0, 9, 0.5, 3.6); c.stroke(); } } }
  c.restore();
}
function flag(c, x, y, s, label, sway, { fill = VIO, text = INK, rot = 0 } = {}) {
  c.save(); c.translate(x, y); c.scale(s, s); c.rotate(sway * 0.12 + rot);
  c.strokeStyle = INK; c.lineWidth = 22; c.beginPath(); c.moveTo(0, 0); c.lineTo(0, -230); c.stroke(); c.strokeStyle = BONE; c.lineWidth = 9; c.stroke();
  c.font = `700 40px ${MONO}`; const w = c.measureText(label).width + 44;
  c.fillStyle = INK; c.fillRect(-9, -249, w + 18, 86); c.fillStyle = fill; c.beginPath(); c.moveTo(0, -240); c.lineTo(w, -240 + sway * 8); c.lineTo(w - 18, -206 + sway * 8); c.lineTo(w, -172 + sway * 8); c.lineTo(0, -172); c.fill();
  c.fillStyle = text; c.textAlign = 'left'; c.textBaseline = 'middle'; c.fillText(label, 18, -205 + sway * 4); c.restore();
}
function sheet(c, x, y, s, rot, label) {
  c.save(); c.translate(x, y); c.rotate(rot); c.scale(s * Math.cos(rot * 1.7) * 0.4 + s * 0.6, s);
  c.fillStyle = INK; c.fillRect(-59, -77, 118, 154); c.fillStyle = BONE; c.fillRect(-50, -68, 100, 136); c.fillStyle = INK; c.font = `700 17px ${MONO}`; c.textAlign = 'center'; c.fillText(label, 0, -44);
  for (let i = 0; i < 5; i++) for (let j = 0; j < 3; j++) c.fillRect(-40 + j * 29, -28 + i * 18, 22, 7); c.restore();
}
function tree(c, x, y, s, seed = 1) {
  c.save(); c.translate(x, y); c.scale(s, s); c.rotate((rnd(seed) - 0.5) * 0.08); c.lineJoin = c.lineCap = 'round';
  for (const [w, col] of [[30, BONE], [16, INK]]) { c.strokeStyle = col; c.lineWidth = w; c.beginPath(); c.moveTo(0, 6); c.lineTo(0, -120); c.stroke(); }
  c.save(); c.translate(0, -190); fleece(c, 92, 104, 9, 0.28); c.fillStyle = INK; c.fill(); c.strokeStyle = BONE; c.lineWidth = 7; c.stroke(); c.lineWidth = 4;
  for (let i = 0; i < 13; i++) { const a = rnd(seed + i * 3) * TAU, q = 0.75 * Math.sqrt(rnd(seed + i * 5)); c.beginPath(); c.arc(Math.cos(a) * 82 * q, Math.sin(a) * 92 * q, 13, 0.3, 2.9); c.stroke(); } c.restore(); c.restore();
}
// What a sheep leaves in the air when it goes faster than its wool.
function leftWool(c, x, y, s, { coat = BONE, sag = 0, flip = false } = {}) {
  c.save(); c.translate(x, y); c.scale(flip ? -s : s, s); c.lineJoin = 'round'; c.translate(26, -135); c.rotate(0.12 + sag * 0.3); c.scale(1 + sag * 0.12, 1 - sag * 0.3); fleece(c, 118, 86, 11, 0.36); c.strokeStyle = INK; c.lineWidth = 22; c.stroke(); c.fillStyle = coat; c.fill();
  c.strokeStyle = INK; c.lineWidth = 6; for (const [ux, uy, r] of [[0.02, -0.5, 17], [0.48, -0.36, 15], [0.62, 0.22, 16], [0.2, 0.12, 18], [0.36, 0.66, 13], [-0.16, 0.6, 14], [-0.5, -0.1, 16], [-0.6, 0.4, 13]]) { c.beginPath(); c.arc(ux * 118, uy * 86, r, 0.5, 3.9); c.stroke(); } c.restore();
}
function bubble(c, x, y, s, { fill = BONE, text = INK, size = 46, tail = 1, a = 1 } = {}) {
  c.save(); c.translate(x, y); c.scale(a, a); c.font = `700 ${size}px ${MONO}`; const w = c.measureText(s).width + 56, h = size * 1.75; c.lineJoin = 'round';
  for (const [g, col] of [[11, INK], [0, fill]]) { c.fillStyle = c.strokeStyle = col; c.lineWidth = g * 2; c.beginPath(); c.moveTo(tail * 26 - 22, -4); c.lineTo(tail * 26 + 22, -4); c.lineTo(tail * 52, 44); c.closePath(); c.fill(); if (g) c.stroke(); c.beginPath(); c.roundRect(-w / 2, -h, w, h, 20); c.fill(); if (g) c.stroke(); }
  mono(c, s, 0, -h / 2 + size * 0.34, size, { align: 'center', fill: text }); c.restore();
}
// The shepherd's crook, its hook's middle at (0, 0) and its shaft going off to the right.
function crook(c, R = 80, len = 1500) {
  const path = () => { c.beginPath(); c.moveTo(len, R); c.lineTo(0, R); c.arc(0, 0, R, Math.PI / 2, Math.PI * 1.86); c.quadraticCurveTo(R * 1.02, -R * 0.12, R * 1.32, -R * 0.40); };
  c.save(); c.lineCap = c.lineJoin = 'round'; for (const [w, col] of [[40, INK], [23, BONE]]) { c.strokeStyle = col; c.lineWidth = w; path(); c.stroke(); }
  c.strokeStyle = INK; c.lineWidth = 3; for (let i = 0; i < 40; i++) { const x = 20 + rnd(i) * len, o = (rnd(i + 9) - 0.5) * 13; c.beginPath(); c.moveTo(x, R + o); c.lineTo(x + 30 + 60 * rnd(i + 4), R + o + 1); c.stroke(); } c.restore();
}
