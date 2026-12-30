// The film, second by second. 120 beats a minute: a beat is half a second. From 8 on every cut falls on a
// whole second and every slam on a beat, so the band (sound.py) never has to stumble to follow.
const FILM = { fps: 24, end: 54.5 };
const CUT = { brand: 5.5, close: 8, wild: 11, herd: 15, fence: 19, work: 23, fast: 27, crook: 37, stare: 43, end: 46, tag: 51 };
const mk = () => { const c = document.createElement('canvas'); c.width = W; c.height = H; return c.getContext('2d'); };
const back = mk(), dogL = mk(), front = mk(), pawL = mk();
let shake = [0, 0], flash = 0, calm = [];
const bump = (t, at, size, len = 0.45) => { const k = t - at; if (k >= 0 && k < len) { const a = size * Math.pow(1 - k / len, 2), f = Math.floor(k * 24); shake = [shake[0] + (rnd(f + at) - 0.5) * 2 * a, shake[1] + (rnd(f + at + 9) - 0.5) * 2 * a]; } };
const heat = (c, draw) => { c.save(); c.globalCompositeOperation = 'lighter'; draw(c); c.restore(); };
const glow = (c, x, y, r, k) => heat(c, () => { const g = c.createRadialGradient(x, y, 0, x, y, r); g.addColorStop(0, `rgba(0,0,255,${k})`); g.addColorStop(0.4, `rgba(0,0,255,${k * 0.35})`); g.addColorStop(1, 'rgba(0,0,255,0)'); c.fillStyle = g; c.fillRect(x - r, y - r, r * 2, r * 2); });
const fill = (c, col) => { c.fillStyle = col; c.fillRect(-200, -200, W + 400, H + 400); };
// How far his mouth is open at `t`: the loudness of his voice (out/voice.js, written by voice.py).
const mouthAt = (t) => typeof VOICE === 'undefined' ? 0 : VOICE.mouth[Math.round(t * FILM.fps)] || 0;
// How wide open a sheep's mouth is: it bleats when the sound does (flock.js).
const says = (t, who) => { let v = 0; for (const [at, w, , d] of SAID) if (w === who && t > at - 0.03 && t < at + d) v = Math.max(v, Math.min(1, (t - at + 0.05) / 0.06) * Math.min(1, (at + d - t) / 0.1) * (0.76 + 0.24 * Math.sin((t - at) * 54))); return v; };
// A value that eases from one key to the next: keys(t, [at, value], …), each move ending at its key.
const keys = (t, ...l) => { let v = l[0][1]; for (const [at, to, len = 0.28] of l) if (t > at - len) v = mix(v, to, smooth(seg(t, at - len, at))); return v; };
const shut = (t, ...at) => at.some((a) => Math.abs(t - a) < 0.085) ? 0 : 1;
// The dog, in his own colours: the only soft thing in a carved world. (x, y) = the middle of his head,
// `size` = the width of his canvas on screen. He speaks for himself.
const perch = (rail, size) => rail - (DogGL.edge[1] - DogGL.centre[1]) * size / DogGL.W;
function dog(t, x, y, size, pose = {}, paws) {
  const k = size / DogGL.W, tall = size * DogGL.H / DogGL.W, px = x - DogGL.centre[0] * k, m = mouthAt(t), p = { lid: 0.36, brow: 0.2, mouth: m, ...pose }; p.pitch = (p.pitch || 0) - 2.5 * m;
  dogL.imageSmoothingQuality = pawL.imageSmoothingQuality = 'high'; dogL.drawImage(DogGL.head(p), px, y - DogGL.centre[1] * k, size, tall);
  if (paws) pawL.drawImage(DogGL.paws(paws), px, paws.railY - DogGL.edge[1] * k, size, tall);
}
// He comes up behind something whose top edge is at `rail`.
function pup(t, x, rail, size, up, pose) { if (up > 0) return dog(t, x, perch(rail, size) + (1 - up) * size * 0.62, size, pose, up > 0.5 ? { up: outB(seg(up, 0.5, 1)), railY: rail } : null); }
const mouthOf = (x, y, s, flip) => [x + (flip ? 84 : -84) * s, y - 122 * s];   // where a sheep keeps its mouth
// A file on its way into a sheep: what is above the mouth is gone.
function meal(c, x, y, s, name, eaten, sway = 0) {
  const w = 360, h = 330; if (eaten >= 1) return; c.save(); c.translate(x, y); c.scale(s, s); c.rotate(sway); c.beginPath(); c.moveTo(-w, 0); for (let i = -6; i <= 6; i++) c.lineTo(i * 34, i % 2 ? 9 : -5); c.lineTo(w, 0); c.lineTo(w, h * 2); c.lineTo(-w, h * 2); c.closePath(); c.clip();
  c.translate(0, -h * eaten - 6); c.fillStyle = INK; c.fillRect(-w / 2 - 12, -12, w + 24, h + 24); c.fillStyle = BONE; c.fillRect(-w / 2, 0, w, h); c.fillStyle = INK; for (let i = 0; i < 6; i++) for (let j = 0; j < 4; j++) if (rnd(i * 4 + j) > 0.12) c.fillRect(-w / 2 + 24 + j * 82, 26 + i * 33, 62, 13); c.fillRect(-w / 2, h - 96, w, 6); mono(c, name, 0, h - 32, 45, { align: 'center', fill: INK }); c.restore();
}

// ---- the fields: a moon in the first shot, the sun in the last ----
function dusk(c, t, { sunY = 640, spin = 0, night = false, sunX = 960 } = {}) {
  fill(c, INK); const sx = sunX, r = 330;
  c.save(); c.translate(sx, sunY);
  if (!night) for (let i = 0; i < 46; i++) { const a = i / 46 * TAU + spin, w = (i % 2 ? 0.020 : 0.034) * (0.8 + 0.5 * rnd(i)), r0 = r * (1.16 + 0.10 * rnd(i + 5)), r1 = r * (2.1 + 2.4 * rnd(i + 30)); c.fillStyle = i % 2 ? bone(1) : bone(1); c.beginPath(); c.moveTo(Math.cos(a - w) * r0, Math.sin(a - w) * r0); c.lineTo(Math.cos(a) * r1, Math.sin(a) * r1); c.lineTo(Math.cos(a + w) * r0, Math.sin(a + w) * r0); c.fill(); }
  c.fillStyle = VIO; c.beginPath(); c.arc(0, 0, r, 0, TAU); c.fill();
  if (night) {
    c.fillStyle = INK; for (const [x, y, q] of [[-130, -120, 46], [60, -190, 26], [150, -40, 60], [-40, 40, 30], [-210, 60, 34], [40, 150, 44]]) { c.globalAlpha = 0.55; c.beginPath(); c.arc(x, y, q, 0, TAU); c.fill(); } c.globalAlpha = 1;
    for (const [x, y, q] of [[-130, -120, 46], [60, -190, 26], [150, -40, 60], [-40, 40, 30], [-210, 60, 34], [40, 150, 44]]) { c.strokeStyle = INK; c.lineWidth = 7; c.beginPath(); c.arc(x, y, q, 0.3, 3.6); c.stroke(); }
  }
  c.restore(); if (night) for (let i = 0; i < 54; i++) { const x = rnd(i * 2.1 + 4) * W, y = rnd(i * 3.7 + 9) * 640, q = (6 + 17 * Math.pow(rnd(i + 60), 2.2)) * (0.8 + 0.3 * Math.sin(t * 3 + i * 2)); if (Math.hypot(x - sx, y - sunY) < r + 60) continue; c.save(); c.translate(x, y); c.rotate(rnd(i) * 0.6); c.fillStyle = BONE; c.beginPath(); for (let a = 0; a < 8; a++) { const w = a % 2 ? q * 0.34 : q; c.lineTo(Math.cos(a * TAU / 8) * w, Math.sin(a * TAU / 8) * w); } c.fill(); c.restore(); }
  c.save();
  c.restore(); glow(c, sx, sunY, 760, 0.30);
  // hills: a ridge, then strokes that follow the slope
  const ridge = (x, k) => k === 0 ? 800 - 95 * Math.sin(x * 0.0026 + 0.6) - 26 * Math.sin(x * 0.011) : 890 - 60 * Math.sin(x * 0.0034 + 2.6) - 14 * Math.sin(x * 0.017 + 1);
  for (const k of [0, 1]) {
    c.fillStyle = INK; c.beginPath(); c.moveTo(-60, H + 60); for (let x = -60; x <= W + 60; x += 16) c.lineTo(x, ridge(x, k)); c.lineTo(W + 60, H + 60); c.fill();
    c.strokeStyle = BONE; c.lineWidth = 6; c.beginPath(); for (let x = -60; x <= W + 60; x += 16) c.lineTo(x, ridge(x, k)); c.stroke();
    for (let i = 0; i < 150; i++) { const x = -40 + i * 13.6 + rnd(i + k * 200) * 9, y = ridge(x, k) + 8, sl = (ridge(x + 8, k) - ridge(x - 8, k)) / 16, l = (22 + 72 * rnd(i * 1.7 + k)) * (0.6 + 0.7 * clamp(sl * 3 + 0.5)); c.lineWidth = 2.6 + 2 * rnd(i + 3); c.beginPath(); c.moveTo(x, y); c.quadraticCurveTo(x + 6 + sl * 40, y + l * 0.5, x + 24 + sl * 70, y + l); c.stroke(); }
  }
  tree(c, 1650, 862, 0.92, 2); tree(c, 1812, 846, 0.62, 5); tree(c, 172, 830, 0.7, 9);
}
function railFence(c, y, { seed = 3, gap = 330, from = 135, sway = 0 } = {}) {
  for (let i = -1; i < 7; i++) post(c, from + i * gap, y - 64 + 12 * rnd(i + seed), 520, seed + i);
  for (const [dy, k] of [[0, 0], [168, 1]]) for (let i = 0; i < 2; i++) { c.save(); c.translate(i * 1000 - 60, y + dy + (rnd(i + k + seed) - 0.5) * 8); c.rotate((rnd(i * 3 + k + seed) - 0.5) * 0.012 + sway); plank(c, 0, 0, 1000, 54, seed + 20 + i + k * 5); c.restore(); }
  for (let i = -1; i < 7; i++) for (const dy of [27, 195]) nails(c, from + i * gap, y + dy);
}

// The first thing on the screen is a file. Then there is less of it: [when, how wide the hole is].
const HOLE = [[0.09, 330], [0.38, 590], [0.71, 930], [1.0, 1640]], pageL = mk();
function page(t, x, y) {
  const c = pageL; c.setTransform(1, 0, 0, 1, 0, 0); c.globalCompositeOperation = 'source-over'; c.clearRect(0, 0, W, H); if (t > 1.2) return null;
  c.translate(960, 540); c.scale(1 + 0.05 * t, 1 + 0.05 * t); c.translate(-960, -540); fill(c, BONE); mono(c, 'patients.csv', 80, 172, 150, { fill: INK }); c.fillStyle = INK; c.fillRect(-100, 226, W + 200, 14);
  mono(c, 'id,age,sex,hba1c,visit,smoker', 86, 312, 62, { fill: INK }); for (let i = 0; i < 12; i++) mono(c, `${1042 + i * 7},${31 + Math.floor(rnd(i) * 52)},${rnd(i + 4) > 0.5 ? 'F' : 'M'},${(5 + 5 * rnd(i + 9)).toFixed(1)},20${19 + Math.floor(rnd(i + 2) * 7)}-0${1 + Math.floor(rnd(i + 6) * 9)}-1${Math.floor(rnd(i + 3) * 9)},${rnd(i + 7) > 0.7 ? 'yes' : 'no'}`, 86, 396 + i * 78, 62, { fill: INK, weight: 400 });
  c.setTransform(1, 0, 0, 1, 0, 0); c.globalCompositeOperation = 'destination-out'; const n = HOLE.filter(([b]) => t >= b).length; if (!n) return c.canvas;
  const r = mix(n > 1 ? HOLE[n - 2][1] : 0, HOLE[n - 1][1], outC(seg(t, HOLE[n - 1][0], HOLE[n - 1][0] + 0.09))), teeth = Math.round(9 + r / 60); c.fillStyle = '#000'; c.beginPath(); c.arc(x, y, r * 0.93, 0, TAU); c.fill(); for (let i = 0; i < teeth; i++) { const a = i / teeth * TAU + n, q = r * (0.90 + 0.10 * rnd(i + n * 9)); c.beginPath(); c.arc(x + Math.cos(a) * q, y + Math.sin(a) * q * 0.94, r * 2.6 / teeth, 0, TAU); c.fill(); } return c.canvas;
}
function openShot(t) {
  const z = 1.10 - 0.10 * outC(seg(t, 0.7, 1.7)) + 0.05 * smooth(seg(t, 1.7, 5.2)), cam = (c) => { c.translate(960, 700); c.scale(z, z); c.translate(-960, -700); }, railY = 790, X = 1390, Y = 1064, S = 1.62, no = 4.45;
  back.save(); cam(back); dusk(back, t, { sunX: 1390, sunY: 420, night: true });
  const chew = t < 1.75 ? Math.sin(t * 19.6) : 0; front.save(); cam(front); railFence(front, railY);
  const face = t > no ? '._.' : shut(t, 1.95, 2.8, 4.1) ? '>_' : '-_'; sheep(front, X, Y, S, { gait: 0, black: true, face, say: says(t, 'black'), squash: chew * 0.16, look: keys(t, [0, 0], [3.0, 0.8], [no + 0.1, 0.2]) });
  const [mx, my] = mouthOf(X, Y, S); if (t > 1.02) meal(front, mx, my + chew * 5, 1.12, 'patients.csv', 0.52 + 0.48 * seg(t, 1.12, 1.62), 0.03 * Math.sin(t * 9));
  const said = t < no - 0.08 && t > 3.6 ? 'Should I eat the backup too?' : t > 2.9 && t < no - 0.08 ? 'You’re absolutely right!' : ''; if (said) { bubble(front, 1330, 520, said, { size: 48, tail: -1 }); calm.push([1330 - said.length * 15 - 50, 415, said.length * 30 + 100, 130]); }
  if (t > no - 0.08) { const a = seg(t, no - 0.08, no + 0.04); front.save(); front.translate(1330, 470); front.scale(mix(2, 1, outC(a)), mix(2, 1, outC(a))); type(front, 'NO.', -260, 90, 520, 250, { edge: 24 }); front.restore(); bump(t, no + 0.04, 24, 0.35); }
  front.restore();
  // he saw all of it
  const e = shut(t, 1.42, 3.45, 4.0); pup(t, (560 - 960) * z + 960, (railY + 6 - 700) * z + 700, 740 * z, 1, { yaw: keys(t, [0, 27], [1.55, 0, 0.3], [3.15, 24], [3.6, 0, 0.2], [3.95, 25, 0.2], [4.2, 0, 0.2], [no, 27, 0.14]), tilt: keys(t, [0, 0], [1.9, -7], [3.1, 0]), pitch: keys(t, [0, 6], [1.55, 0]), ears: 14 * Math.sin(Math.PI * seg(t, 0.72, 1.1)) + 12 * Math.sin(Math.PI * seg(t, 2.95, 3.25)), eyes: [e, e], brow: keys(t, [0, 0.2], [no, 0.6, 0.14]), lid: keys(t, [0, 0.12], [1.55, 0.42], [4.2, 0.60, 0.2], [no, 0.40, 0.14]) });
  const [px, py] = [(mx - 960) * z + 960, (my - 60 - 700) * z + 700], left = page(t, px, py); if (left) { front.drawImage(left, 0, 0); pawL.save(); pawL.globalCompositeOperation = 'destination-out'; pawL.drawImage(left, 0, 0); pawL.restore(); if (t < 0.74) calm.push([60, 40, 1180, 160]); }
  for (const [n, [b, r]] of HOLE.entries()) { bump(t, b + 0.02, 20 + n * 12, 0.26); for (let i = 0; i < 12; i++) { const a = t - b, an = rnd(i + n * 20) * TAU, v = 500 + 900 * rnd(i + 3), life = 0.55; if (a <= 0 || a > life) continue; const q = (16 + 30 * rnd(i + 8)) * (1 - a / life * 0.5); front.save(); front.translate(px + Math.cos(an) * (r * 0.8 + v * a), py + Math.sin(an) * (r * 0.8 + v * a) + 1500 * a * a); front.rotate(a * 14 * (rnd(i) - 0.5)); front.fillStyle = INK; front.fillRect(-q - 8, -q * 0.7 - 8, q * 2 + 16, q * 1.4 + 16); front.fillStyle = BONE; front.fillRect(-q, -q * 0.7, q * 2, q * 1.4); front.fillStyle = INK; front.fillRect(-q * 0.6, -4, q * 1.1, 7); front.restore(); } }
  if (t > 5.1) { fill(back, INK); for (const c of [dogL, front, pawL]) c.clearRect(0, 0, W, H); calm = []; }
}

// ---- the name, and whoever was standing under it ----
function nameShot(t) {
  const k = t - CUT.brand, z = 1 + 0.04 * seg(t, CUT.brand, CUT.close), G = 800; fill(back, VIO); back.save(); back.translate(960, 560); back.scale(z, z); back.translate(-960, -560);
  back.fillStyle = INK; back.fillRect(-100, G - 4, W + 200, 600); back.strokeStyle = BONE; for (let i = 0; i < 80; i++) { back.lineWidth = 2 + rnd(i) * 3; const x = -60 + rnd(i + 3) * 2050, y = G + 26 + rnd(i + 9) * 60; back.beginPath(); back.moveTo(x, y); back.lineTo(x + 5, y - 16 - 12 * rnd(i)); back.stroke(); }
  const fall = seg(k, -0.2, 0), dy = -(1 - inC(fall)) * 1000 + (k > 0 ? Math.sin(k * 44) * 12 * Math.exp(-k * 13) : 0);
  if (k < 0) sheep(back, 1480, G + 4, 1.25, { gait: 0, say: says(t, 'under'), nod: k > -0.2 ? -0.3 : 0, face: k > -0.13 ? '!_' : '>_' });
  else { // it stepped aside. its coat did not
    back.save(); back.translate(1400, G - 6); fleece(back, 260, 26, 15, 0.42); back.strokeStyle = INK; back.lineWidth = 20; back.stroke(); back.fillStyle = BONE; back.fill(); back.restore();
    const a = outB(seg(k, 0, 0.22)), cold = Math.sin(k * 80) * 2.5 * (0.5 + 0.5 * Math.sin(k * 5)); sheep(back, mix(1560, 1722, a) + cold, G + 4 - Math.sin(Math.PI * seg(k, 0, 0.22)) * 120, 1.2, { gait: 0, wool: 0, say: says(t, 'under'), face: k > 1.4 && k < 1.52 ? '-_-' : '._.', look: k > 1.2 ? 0.7 : 0 }); }
  if (fall > 0) type(back, 'CORRAL', 110, G - 30 + dy, 1320, 440, { fill: BONE, edge: 26 });
  for (let i = 0; i < 16; i++) { const a = k - rnd(i + 40) * 0.04, life = 0.9 + 1.6 * rnd(i); if (a < 0 || a > life) continue; const an = Math.PI * (1.15 + 0.7 * rnd(i + 2)), v = 420 + 620 * rnd(i + 3), dr = (1 - Math.exp(-a * 2.6)) / 2.6, q = (13 + 20 * rnd(i + 8)) * (1 - Math.pow(a / life, 3)); if (q < 3) continue; puff(back, 1480 + (rnd(i + 6) - 0.5) * 320 + Math.cos(an) * v * dr * 1.4, G - 30 + Math.sin(an) * v * dr * 1.7 + 130 * a * a, q, i, { fill: BONE, line: INK }); }
  const small = (str, y, w, h, from, col) => { const a = seg(k, from, from + 0.12); if (a > 0) { back.save(); back.translate(770, y); back.scale(mix(1.9, 1, outC(a)), mix(1.9, 1, outC(a))); back.translate(-770, -y); type(back, str, 770 - w / 2, y, w, h, { fill: col }); back.restore(); bump(t, CUT.brand + from + 0.1, 9, 0.25); } };
  small('I BUILT A', 246, 700, 122, 0.38, INK); small('FOR AI AGENTS', 976, 900, 108, 0.88, BONE);
  back.restore(); if (k >= 0) flash = Math.max(flash, 0.6 * Math.pow(1 - seg(k, 0, 0.14), 2)); bump(t, CUT.brand, 60, 0.6);
}

// ---- the two times he looks straight at you ----
function portrait(c, t, x, y, r, sun, ray) {
  c.save(); c.translate(x, y); c.fillStyle = ray; for (let i = 0; i < 40; i++) { const a = i / 40 * TAU + t * 0.05, w = i % 2 ? 0.018 : 0.034, r0 = r * (1.10 + 0.08 * rnd(i)), r1 = r * (2.2 + 2.2 * rnd(i + 30)); c.beginPath(); c.moveTo(Math.cos(a - w) * r0, Math.sin(a - w) * r0); c.lineTo(Math.cos(a) * r1, Math.sin(a) * r1); c.lineTo(Math.cos(a + w) * r0, Math.sin(a + w) * r0); c.fill(); }
  c.fillStyle = sun; c.beginPath(); c.arc(0, 0, r, 0, TAU); c.fill(); c.restore();
}
function closeShot(t) {   // his condolences
  const k = t - CUT.close, z = 1 + 0.06 * smooth(seg(k, 0, 3)); fill(back, INK); portrait(back, t, 1365, 560, 440 * z, VIO, BONE);
  dog(t, 1365, 520 + 4 * Math.sin(k * 2), 1300 * z, { tilt: keys(k, [0, 0], [1.35, -11, 0.3]), yaw: keys(k, [0, -12], [0.4, -3, 0.4], [1.3, 0]), ears: keys(k, [0, 0], [1.35, 13, 0.3]), eyes: [shut(k, 1.02, 2.72), shut(k, 1.02, 2.72)], brow: keys(k, [0, 0.35], [1.3, -0.45, 0.3]), lid: keys(k, [0, 0.42], [1.3, 0.06, 0.3]) });
  const T = (str, y, h, from) => k > from && type(back, str, 100, y, 610, h, { edge: 20, each: (g) => { const a = seg(k, from + g.i * 0.015, from + g.i * 0.015 + 0.1); return a <= 0 ? { hide: 1 } : { dx: (1 - outC(a)) * -500 }; } });
  T('IT’S A', 300, 120, -0.02); T('DATA', 478, 138, 0.2); T('SCIENCE', 656, 138, 0.45); T('IDE.', 834, 138, 0.7);
  if (k > 1.35) { back.fillStyle = INK; back.fillRect(92, 884, 480, 76); mono(back, '(my condolences)', 104, 936, 48); calm.push([80, 876, 520, 90]); }
  bump(t, CUT.close + 0.02, 14, 0.25);
}
function stareShot(t) {   // and what he thinks of it
  const k = t - CUT.stare, soft = smooth(seg(k, 1.9, 2.2)), z = 1 + 0.06 * smooth(seg(k, 0, 1.5)) - 0.03 * soft; fill(back, INK); portrait(back, t, 960, 470, 420 * z, VIO, BONE);
  dog(t, 960, 430, 1220 * z, { pitch: mix(5, -1, soft), tilt: 11 * soft, ears: 12 * soft, brow: mix(0.6, -0.25, soft), lid: mix(0.44, 0, soft), eyes: [shut(k, 1.82, 2.6), shut(k, 1.82, 2.6)] });
  const a = seg(k, 0.38, 0.5); if (a > 0) { front.save(); front.translate(960, 1000); front.scale(mix(1.8, 1, inC(a)), mix(1.8, 1, inC(a))); front.rotate(-0.012); type(front, 'NOT TODAY.', -640, 34, 1280, 196, { edge: 28 }); front.restore(); bump(t, CUT.stare + 0.5, 30, 0.4); }
}

// ---- data lies: the p-value, and the p-value underneath ----
function liesShot(t) {
  const k = t - CUT.wild; fill(back, BONE);
  type(back, 'DATA', 120, 300, 700, 210, { fill: INK, each: (g) => { const a = seg(k, g.i * 0.04, g.i * 0.04 + 0.12); return a <= 0 ? { hide: 1 } : { dy: -(1 - outC(a)) * 340 }; } });
  const at = 0.38; if (k > at) type(back, 'LIES.', 110, 1000, 1700, 620, { fill: INK, each: (g) => { const a = seg(k, at + g.i * 0.03, at + g.i * 0.03 + 0.12); return a <= 0 ? { hide: 1 } : { sy: outB(a), dy: (1 - outB(a)) * 310, rot: g.i === 1 ? 0.05 * smooth(seg(k, 2.1, 2.22)) : 0 }; } });
  // the label was hiding something
  const X = 1090, Y = 150, on = seg(k, 0.9, 1), d = k - 1.965, r = d > 0 ? 1.38 * (1 - Math.exp(-d * 5) * Math.cos(d * 11)) : 0;
  if (on > 0) { if (d > 0) mono(back, 'p = 0.051', X + 40, Y + 98, 96, { fill: INK }); back.save(); back.translate(X, Y); back.rotate(r - 0.02); back.scale(mix(1.5, 1, outC(on)), mix(1.5, 1, outC(on))); back.fillStyle = INK; back.fillRect(-14, -14, 628, 168); back.fillStyle = VIO; back.fillRect(-3, -3, 606, 146); if (r < 0.7) { mono(back, 'p = 0.049', 40, 100, 96, { fill: INK }); } else { back.save(); mono(back, 'p = 0.049', 40, 100, 96, { fill: INK }); back.restore(); } nails(back, 22, 24); if (d < 0) nails(back, 578, 24); back.restore(); calm.push([X - 30, Y - 30, 700, 200]); }
  if (d > 0 && d < 1) { back.fillStyle = INK; back.beginPath(); back.arc(X + 578 + d * 160, Y + 24 - d * 260 + d * d * 1500, 9, 0, TAU); back.fill(); }
  bump(t, CUT.wild + 0.1, 16, 0.25); bump(t, CUT.wild + at + 0.12, 34, 0.35); bump(t, CUT.wild + 1, 10, 0.2);
  if (k > 2.75) { mono(back, '(it happens)', X + 236, Y + 196, 50, { fill: INK }); calm.push([X + 210, Y + 144, 420, 76]); }
}

// ---- agents lie faster: the flock ----
const HERD = [...Array(28)].map((_, i) => ({ i, row: (i * 3) % 4, x: 2150 + i * 168 + rnd(i) * 90 + ((i * 3) % 4) * 60, s: 0.80 + ((i * 3) % 4) * 0.22, y: 806 + ((i * 3) % 4) * 90, ph: rnd(i + 70), v: 1560 + ((i * 3) % 4) * 60 + rnd(i + 2) * 60, face: ['>_', '>_', '$_', '>>', '>_', '#_'][i % 6], coat: i % 8 === 5 ? VIO : BONE, black: i === 1, label: { 1: 'rm -rf', 6: '“all tests pass”', 11: '“it was staging”', 16: '“fixed.”', 21: '“trust me”' }[i] })).sort((a, b) => a.row - b.row);
function dust(c, t, x, y, seed, s) { for (let i = 0; i < 4; i++) { const a = ((t * 2.2 + i * 0.25 + seed) % 1), q = Math.floor(t * 2.2 + i * 0.25 + seed); puff(c, x + 90 * s + a * 230 * s, y - 12 - a * 62 * s * rnd(q + i), (12 + 44 * a) * (1 - a * a) * 1.5 * s, q + i * 3 + seed * 9); } }
function herdShot(t) {
  const k = t - CUT.herd; fill(back, INK);
  for (let i = 0; i < 70; i++) { const y = 742 + i * i * 0.075, x = ((rnd(i + 3) * 2700 + k * (500 + i * 16)) % 2700) - 380; back.strokeStyle = BONE; back.lineWidth = 2 + i * 0.05; back.beginPath(); back.moveTo(x, y); back.lineTo(x + 60 + 180 * rnd(i + 8), y); back.stroke(); }
  
  const knocked = (g, base) => { const hitT = 0.55 + (2150 - g.x) / 1650, d = k - hitT; if (d < 0) return null; const v = rnd(g.i + base); return { dx: -d * (700 + 700 * v), dy: -d * (900 + 500 * v) + d * d * 2300, rot: -d * (3 + 5 * v) }; };
  type(back, 'AGENTS LIE', 130, 316, 1200, 168, { each: (g) => { const a = seg(k, g.i * 0.025, g.i * 0.025 + 0.12); return a <= 0 ? { hide: 1 } : { dx: (1 - outC(a)) * 900}; } });
  if (k > 0.38) type(back, 'FASTER.', 130, 690, 1660, 330, { edge: 14, each: (g) => { const a = seg(k, 0.38, 0.5), q = knocked(g, 5); return q ? q : { sx: mix(1.7, 1, outC(a)), sy: mix(1.7, 1, outC(a)), rot: Math.sin(k * 34 + g.i * 2) * 0.012 * seg(k, 0.75, 1.1) }; } });
  for (const b of HERD) { const x = b.x - Math.max(0, k - 0.45) * b.v; if (x < -520 || x > 2500) continue; const run = k * 3.1 + b.ph; dust(back, t, x, b.y, b.ph, b.s); if (b.label) flag(back, x + 60 * b.s, b.y - 240 * b.s - Math.abs(Math.sin(run * TAU)) * 24 * b.s, b.s * 0.95, b.label, Math.sin(run * TAU + 1)); sheep(back, x, b.y, b.s * 0.98, { run, face: b.face, coat: b.coat, black: b.black, rot: -0.04, say: says(t, `h${b.i}`) }); }
  for (let i = 0; i < 22; i++) { const born = 0.95 + i * 0.16, a = k - born; if (a < 0 || a > 1.5) continue; sheet(back, 1900 - ((i * 7) % 17) * 100 - a * (420 + 300 * rnd(i)), 760 - a * (780 + 300 * rnd(i + 4)) + a * a * 620, 0.9 + rnd(i + 2) * 0.7, a * (3 + 4 * rnd(i + 7)) * (i % 2 ? 1 : -1), ['sales', 'patients', 'final', 'final_v2', 'survey'][i % 5]); }
  const rumble = seg(k, 0.3, 1.0) * (1 - seg(k, 3.6, 4)); shake = [shake[0] + (rnd(Math.floor(t * 24)) - 0.5) * 24 * rumble, shake[1] + (rnd(Math.floor(t * 24) + 7) - 0.5) * 24 * rumble]; bump(t, CUT.herd + 0.5, 18, 0.25);
}

// ---- so I built a fence ----
const PENNED = [...Array(12)].map((_, i) => { const near = i < 6; return { i, row: near ? 1 : 0, stop: near ? 150 + i * 356 : 330 + (i - 6) * 356 + 24 * rnd(i), s: near ? 1.2 : 0.92, y: near ? 896 : 768, at: 1.0 + (near ? i : i - 6) * 0.12 + rnd(i) * 0.12, face: ['>_', '$_', '>_', '#_', '>_', '>_', '>_', '>>', '>_', '>_', '$_', '>_'][i], coat: i === 4 || i === 7 ? VIO : BONE, black: i === 2 }; }).sort((a, b) => a.row - b.row || a.i - b.i);
function fenceShot(t) {
  const k = t - CUT.fence; fill(back, VIO);
  back.fillStyle = INK; back.fillRect(-100, 742, W + 200, 500); back.strokeStyle = bone(1); for (let i = 0; i < 90; i++) { back.lineWidth = 2 + rnd(i) * 2; const x = rnd(i + 3) * W, y = 762 + rnd(i + 9) * 300; back.beginPath(); back.moveTo(x, y); back.lineTo(x + 20 + 50 * rnd(i + 4), y - 5); back.stroke(); }
  for (const b of PENNED) { const a = seg(k, b.at - 0.75, b.at), x = mix(2400 + b.i * 90, b.stop, 1 - Math.pow(1 - a, 1.5)), run = a < 1 ? k * 3 + rnd(b.i) : 0, d = Math.max(0, k - b.at), sq = Math.exp(-d * 7) * Math.sin(d * 24) * (a >= 1 ? 1 : 0), look = Math.sign(Math.sin(k * 2.1 + b.i * 1.3)) * seg(k, 2, 2.2);
    sheep(back, x, b.y, b.s, { run, gait: a < 1 ? 1 : 0, squash: sq * 1.4, face: k > 2.4 + rnd(b.i + 9) * 0.6 && Math.sin(k * 3 + b.i * 2) > 0.7 ? '-_-' : b.face, look, coat: b.coat, black: b.black, rot: a < 1 ? -0.04 : sq * 0.06, say: says(t, `p${b.i}`) }); }
  for (let i = 0; i < 6; i++) { const f = 0.25 * i, a = seg(k, f - 0.10, f), x = 70 + i * 356; if (a <= 0) continue; const d = k - f, dy = -(1 - inC(a)) * 1100 + (d > 0 ? Math.sin(d * 40) * 12 * Math.exp(-d * 12) : 0); post(front, x, 772 + dy + 14 * rnd(i), 460, 11 + i, 74);
    if (d > 0 && d < 0.5) for (const q of [-1, 1]) puff(front, x + q * (40 + d * 260), 1010 - d * 70, 58 * (1 - d * 2) + 8, i + q, { fill: bone(0.5) }); bump(t, CUT.fence + f, 20, 0.22); }
  for (const [j, y, from] of [[0, 862, 1.5], [1, 986, 1.75]]) { const a = seg(k, from - 0.14, from); if (a > 0) { const d = Math.max(0, k - from); front.save(); front.translate(mix(-2300, 0, outC(a)), y); front.rotate((j ? 1 : -1) * 0.006); plank(front, -60, 0, 2050, 66, 31 + j); front.restore(); if (k > from) for (let i = 0; i < 6; i++) nails(front, 70 + i * 356, y + 33); bump(t, CUT.fence + from, 16, 0.25); } }
  const line = (s, x, y, w, h, from) => type(back, s, x, y, w, h, { fill: INK, each: (g) => { const a = seg(k, from + g.i * 0.02, from + g.i * 0.02 + 0.12); return a <= 0 ? { hide: 1 } : { sy: outB(a), dy: (1 - outB(a)) * h * 0.5 }; } });
  if (k > 1) line('SO I BUILT', 420, 172, 1080, 100, 1); if (k > 1.88) { type(back, 'A FENCE.', 260, 436, 1400, 220, { fill: BONE, edge: 20, each: (g) => { const a = seg(k, 1.88, 2); return { sx: mix(1.6, 1, outC(a)), sy: mix(1.6, 1, outC(a)) }; } }); bump(t, CUT.fence + 2, 22, 0.3); }
  if (k > 2.45) { mono(back, '(prayer did not scale)', 960, 512, 44, { align: 'center', fill: INK }); calm.push([600, 470, 720, 62]); }
  pup(t, 1684, 868, 560, outB(seg(k, 2.05, 2.35)), { yaw: keys(k, [2.1, 0], [3.85, -30, 0.2]), tilt: keys(k, [2.3, 0], [2.6, -8]), ears: 14 * Math.sin(Math.PI * seg(k, 2.2, 2.6)), eyes: [shut(k, 2.36), shut(k, 2.36)], lid: 0.5 });
}

// ---- they do the work: the wool becomes the chart ----
const YIELD = [90, 128, 112, 170, 206, 190, 268, 330, 306, 410, 480, 560], monthX = (i) => 150 + i * 128, strandX = (k) => Math.min(monthX(11), monthX(0) + (k * 6 - 1) * 128), workX = (k) => Math.min(monthX(11), strandX(k) + 150);   // a month every sixth of a second, and the band plays each one
const yarnY = (x, gy) => { const q = clamp((x - monthX(0)) / 128, -1.6, 11), i = Math.floor(q), f = q - i; const v = (n) => n < 0 ? Math.max(26, 90 + n * 44) : YIELD[Math.min(n, 11)]; return gy - mix(v(i), v(i + 1), smooth(f)); };
function workShot(t) {
  const k = t - CUT.work, gy = 880, px = workX(k), done = k > 2, atop = px >= monthX(11), wool = 1 - 0.0 - seg(px, -100, monthX(11)), run = k * 2.6; fill(back, BONE);
  back.fillStyle = INK; back.fillRect(-100, gy, W + 200, 400);
  back.strokeStyle = BONE; for (let i = 0; i < 110; i++) { back.lineWidth = 2 + rnd(i) * 3; const x = rnd(i + 3) * W, y = gy + 84 + rnd(i + 9) * 110; back.beginPath(); back.moveTo(x, y); back.lineTo(x + 5, y - 15 - 12 * rnd(i)); back.moveTo(x + 9, y); back.lineTo(x + 16, y - 12 - 10 * rnd(i + 5)); back.stroke(); }
  // what it leaves behind: a hill of tone under a strand of violet wool
  const end = strandX(k), pts = []; for (let x = -60; x <= end; x += 10) pts.push([x, yarnY(x, gy) + Math.sin(x * 0.11) * 3]);
  if (pts.length > 1) {
    back.fillStyle = bone(0.62); back.beginPath(); back.moveTo(-60, gy); for (const q of pts) back.lineTo(...q); back.lineTo(pts[pts.length - 1][0], gy); back.fill();
    const lift = done || px - end < 118 ? [] : [[px - 118, yarnY(px, gy) - 34], [px - 88, yarnY(px, gy) - 82]], line = [...pts, ...lift]; back.lineCap = back.lineJoin = 'round';
    for (const [w, col] of [[34, INK], [19, VIO]]) { back.strokeStyle = col; back.lineWidth = w; back.beginPath(); line.forEach((q, i) => i ? back.lineTo(...q) : back.moveTo(...q)); back.stroke(); }
    back.strokeStyle = INK; back.lineWidth = 3; for (let i = 1; i < pts.length; i += 2) { const [x, y] = pts[i]; back.beginPath(); back.moveTo(x - 5, y + 8); back.lineTo(x + 5, y - 8); back.stroke(); }
    YIELD.forEach((h, i) => { const x = monthX(i), a = outB(seg(k, (i + 1) / 6, (i + 1) / 6 + 0.1)); if (end < x) return; back.save(); back.translate(x, gy - h); back.scale(a, a); back.fillStyle = INK; back.beginPath(); back.arc(0, 0, 25, 0, TAU); back.fill(); back.fillStyle = BONE; back.beginPath(); back.arc(0, 0, 15, 0, TAU); back.fill(); back.restore(); if (k > 2.1) mono(back, 'JFMAMJJASOND'[i], x, gy + 56, 46, { align: 'center', fill: BONE }); });
  }
  if (k > 2.1) calm.push([0, gy + 6, W, 62]);
  const T = (s, y, from) => k > from && type(back, s, 110, y, 760, 124, { fill: INK, edge: 14, edgeFill: BONE, each: (g) => { const a = seg(k, from + g.i * 0.03, from + g.i * 0.03 + 0.13); return a <= 0 ? { hide: 1 } : { dy: (1 - outB(a)) * -130, rot: (1 - a) * -0.3 }; } });
  T('THEY DO', 206, 0); T('THE WORK.', 366, 0.5);
  const sl = Math.atan2(yarnY(px + 40, gy) - yarnY(px - 40, gy), 80) * (done ? 0 : 0.7), shiver = done ? Math.sin(k * 90) * 3 * (1 - seg(k, 3.2, 3.6)) : 0;
  back.save(); back.translate(px + shiver, yarnY(px, gy) - (done ? 14 : 4)); back.rotate(sl); sheep(back, 0, 0, 0.92, { run: atop ? 0 : run, gait: atop ? 0 : 0.7, flip: true, say: says(t, 'cold'), coat: done ? BONE : VIO, wool: done ? 0 : Math.max(0.12, wool - 0.05), face: done ? '._.' : '>_' }); back.restore();
  if (!done) for (let i = 0; i < 6; i++) { const a = (k * 2.6 + i / 6) % 1, q = Math.floor(k * 2.6 + i / 6); puff(back, px - 90 - a * 120, yarnY(px, gy) - 110 - a * 90 * rnd(q + i), 15 * (1 - a) + 4, q + i, { fill: VIO, line: INK }); }
  if (k > 2.6) { mono(back, '(you take the credit)', 112, 446, 46, { fill: INK }); calm.push([90, 394, 900, 80]); }
  bump(t, CUT.work + 2, 10, 0.25);
}

// ---- how fast: the published figures, each one played in real time ----
// corral-term.dev/docs/performance: R ready in 0.51 s is the slowest of sixteen starts; 174 MB is a whole
// workspace without herdr (199 with it); 8 ms, the median of a one-line `corral eval`; 33 ms, View()'s sort.
const CARDS = [
  { bg: VIO, label: 'R IS READY IN', n: '0.51 s', joke: '(no time to rethink your career)', note: 'slowest of 16 starts' },
  { bg: INK, label: 'THE WHOLE IDE FITS IN', n: '174 MB', joke: '(Electron declined to comment)', note: 'in use, R included. 199 MB with herdr' },
  { bg: BONE, label: 'AN AGENT ASKS, R ANSWERS IN', n: '8 ms', joke: '(wrong answers arrive just as fast)', note: 'one-line request, median' },
  { bg: VIO, label: 'SORTING 10,000,000 ROWS', n: '33 ms', joke: '(nobody will read them)', note: 'median of 10, in View(). one frame of this video is 42' }];
const CARD_AT = [0, 2.5, 5, 7.5], JOKE_AT = [1.15, 1.1, 1.1, 1.1];
const FLOCK = [0.80, 0.42, 1.08, 0.34, 0.94, 0.54, 0.66];
function fastShot(t) {
  const n = CARD_AT.findLastIndex((a) => t - CUT.fast >= a), k = t - CUT.fast - CARD_AT[n], c = CARDS[n], dark = c.bg === INK, ink = dark ? BONE : INK, gy = n === 3 ? 960 : 900; fill(back, c.bg);
  back.fillStyle = INK; if (!dark) back.fillRect(-100, gy - 6, W + 200, 400); back.strokeStyle = BONE; for (let i = 0; i < 70; i++) { const x = rnd(i + 3 + n) * W, y = gy + 26 + rnd(i + 9) * 60; if (y > 1000 && x < 1640) continue; back.lineWidth = 2 + rnd(i) * 3; back.beginPath(); back.moveTo(x, y); back.lineTo(x + 5, y - 14 - 10 * rnd(i)); back.stroke(); }
  // the stage, each card its own
  let on = 0.5, num = c.n;
  if (n === 0) { // a stopwatch at its real speed, and a sheep that leaves its wool behind
    const go = 0.25, run = Math.max(0, k - go); on = 0; num = Math.min(0.51, run).toFixed(2) + ' s'; const x = 1420 + 9000 * run * run + 1500 * run, back2 = outB(seg(k, 1.15, 1.4));
    if (x < 2300) { if (run > 0) for (let i = 0; i < 9; i++) { back.strokeStyle = BONE; back.lineWidth = 5; const y = gy - 40 - i * 26; back.beginPath(); back.moveTo(x - 120 - 420 * rnd(i) * seg(run, 0, 0.1), y); back.lineTo(x - 90, y); back.stroke(); } sheep(back, x, gy, 1.25, { flip: true, run: run * 6, gait: run > 0 ? 1.1 : 0, squash: run > 0 ? -0.6 : seg(k, 0, go) * 0.9, wool: run > 0 ? 0 : 1, rot: run > 0 ? 0.1 : 0, say: says(t, 'late') }); }
    if (run > 0) { const f = inC(seg(k, 0.76, 1.02)); leftWool(back, 1420, gy - 10 + f * 58 + 5 * Math.sin(k * 30) * (1 - f), 1.25, { flip: true, sag: f }); for (let i = 0; i < 7; i++) puff(back, 1330 - run * 160 * rnd(i) + i * 26, gy - 20 - run * 90 * rnd(i + 3), 46 * (1 - seg(run, 0, 0.55)), i); }
    if (k > 1.15) sheep(back, mix(2160, 1826, back2), gy, 1.25, { wool: 0, face: k > 1.6 ? '-_-' : '>_', gait: 0 });
    bump(t, CUT.fast + go + 0.51, 14, 0.25);
  } else if (n === 1) { // on the scale: the needle hardly moves
    const a = seg(k, 0.22, 0.5), land = k > 0.5 ? Math.exp(-(k - 0.5) * 5) * Math.sin((k - 0.5) * 30) : 0, X = 1490; on = 0.42;
    back.lineJoin = 'round'; back.beginPath(); back.moveTo(X - 120, 690); back.lineTo(X + 120, 690); back.lineTo(X + 185, gy); back.lineTo(X - 185, gy); back.closePath(); back.fillStyle = VIO; back.strokeStyle = BONE; back.lineWidth = 9; back.fill(); back.stroke();
    back.fillStyle = BONE; back.beginPath(); back.arc(X, 806, 84, 0, TAU); back.fill(); back.strokeStyle = INK; back.lineWidth = 7; back.stroke(); for (let i = 0; i <= 10; i++) { const q = -2.3 + i * 0.46 - Math.PI / 2; back.lineWidth = i % 5 ? 5 : 9; back.beginPath(); back.moveTo(X + Math.cos(q) * 60, 806 + Math.sin(q) * 60); back.lineTo(X + Math.cos(q) * 74, 806 + Math.sin(q) * 74); back.stroke(); }
    const q = -2.3 + (k > 0.5 ? 0.16 : 0) + land * 0.5 - Math.PI / 2; back.strokeStyle = INK; back.lineWidth = 10; back.lineCap = 'round'; back.beginPath(); back.moveTo(X, 806); back.lineTo(X + Math.cos(q) * 62, 806 + Math.sin(q) * 62); back.stroke(); back.fillStyle = INK; back.beginPath(); back.arc(X, 806, 13, 0, TAU); back.fill();
    plank(back, X - 220, 664 + land * 9, 440, 30, 12, { grain: INK }); sheep(back, X - 14, 668 + land * 9 - (1 - inC(a)) * 760, 1.12, { gait: 0, squash: k > 0.5 ? land * 1.5 : -0.5, face: k < JOKE_AT[n] ? '>_' : '-_-', say: says(t, 'scale') });
  } else if (n === 2) { // the answer is there on the next frame
    const ask = 0.455; on = ask + 1 / 24; sheep(back, 1500, gy, 1.3, { gait: 0, coat: VIO, say: says(t, 'asks'), face: k < JOKE_AT[n] ? '>_' : Math.sin(k * 1.9) > -0.8 ? '-_-' : '>_', squash: k > ask ? 0.8 * Math.exp(-(k - ask) * 6) * Math.sin((k - ask) * 26) : 0 });
    if (k >= ask - 0.25) bubble(back, 1290, 470, 'mean(age)', { fill: VIO, text: INK, size: 50, tail: 1, a: outB(seg(k, ask - 0.25, ask - 0.12)) }); if (k >= on) { bubble(back, 1650, 372, '[1] 412', { size: 50, tail: -1 }); calm.push([1130, 370, 330, 110], [1500, 272, 300, 110]); }
  } else { // seven sheep, out of order; one frame later, in order
    const at = 0.455; on = at + 1 / 24; const done = k >= on, l = done ? [...FLOCK].sort((a, b) => a - b) : FLOCK, wide = l.reduce((a, b) => a + b * 305 + 14, 0); let x = 960 - wide / 2;
    for (const [i, z] of l.entries()) { sheep(back, x + z * 180, gy, z, { gait: 0, say: done ? says(t, `s${i}`) : 0, face: done ? (k < JOKE_AT[n] ? '>_' : Math.sin(k * 1.9) > -0.8 ? '-_-' : '>_') : k > 0.2 && Math.sin(k * 20 + i * 2) > 0.7 ? '-_' : '>_', coat: FLOCK.indexOf(z) === 4 ? VIO : BONE, black: FLOCK.indexOf(z) === 0, squash: done ? 0.9 * Math.exp(-(k - on) * 7) * Math.sin((k - on) * 28 + i * 0.5) : 0 }); x += z * 305 + 14; }
  }
  // the words
  const small = n === 3, ly = small ? 172 : 250, ny = small ? 478 : 616, nh = small ? 236 : 312, nw = small ? 900 : 1000;
  type(back, c.label, 110, ly, 1240, 104, { fill: ink, each: (g) => { const a = seg(k, g.i * 0.008, g.i * 0.008 + 0.1); return a <= 0 ? { hide: 1 } : { dy: (1 - outC(a)) * -120 }; } });
  if (n === 0 ? k > 0.1 : k >= on) { const a = n === 0 ? 1 : seg(k, on, on + 0.12), pop = n === 0 ? 1 + 0.10 * Math.exp(-Math.max(0, k - 0.76) * 9) * (k > 0.76 ? 1 : 0) : mix(1.5, 1, outC(a)); back.save(); back.translate(110, ny); back.scale(pop, pop); type(back, num, 0, 0, nw, nh, { fill: n === 2 ? VIO : BONE, edge: dark ? 0 : 24 }); back.restore(); if (n) bump(t, CUT.fast + CARD_AT[n] + on + 0.08, 18, 0.3); }
  const later = JOKE_AT[n]; if (k > later) { const y = small ? 560 : 706; mono(back, c.joke, 116, y, 44, { fill: ink }); calm.push([96, y - 52, 1060, 76]); }
  if (k > 0.3) { mono(back, `${c.note} · corral-term.dev/docs/performance`, 110, 1050, 27, { fill: BONE }); back.fillStyle = INK; calm.push([90, 1016, 1560, 50]); }
}

// ---- you call the shots: the black sheep and the crook ----
function popup(c, k, press) {
  const a = seg(k, 0, 0.12); if (a <= 0) return; const x = 330, y = 84, w = 1260, h = 400, vy = VIO;
  c.save(); c.translate(0, -(1 - outC(a)) * 560); calm.push([x - 30, y - 34, w + 60, h + 64]);
  c.fillStyle = INK; c.fillRect(x - 26, y - 26, w + 52, h + 52); c.strokeStyle = BONE; c.lineWidth = 7; c.strokeRect(x, y, w, h);
  c.fillStyle = INK; c.fillRect(x + 34, y - 24, 750, 48); mono(c, 'Corral: approve the agent’s code', x + 48, y + 13, 37);
  mono(c, 'An agent wants to run this in your R console', x + 48, y + 98, 41); mono(c, 'Asks because it deletes files: unlink', x + 48, y + 158, 41, { fill: vy });
  mono(c, '1', x + 48, y + 236, 41, { fill: vy }); mono(c, 'unlink("patients.csv")', x + 104, y + 236, 41);
  mono(c, 'Enter', x + 48, y + 344, 41); mono(c, 'run it', x + 190, y + 344, 41, { weight: 400 });
  if (press) { c.fillStyle = BONE; c.fillRect(x + 410, y + 300, 250, 62); } mono(c, 'n', x + 428, y + 344, 41, { fill: press ? INK : BONE }); mono(c, 'refuse', x + 472, y + 344, 41, { weight: 400, fill: press ? INK : BONE });
  mono(c, 'r', x + 722, y + 344, 41); mono(c, 'refuse, saying why', x + 766, y + 344, 41, { weight: 400 }); c.restore();
}
function crookShot(t) {
  const k = t - CUT.crook, catchT = 2, stop = k > catchT, kk = Math.min(k, catchT), gy = 930; fill(back, INK);
  const pan = kk * 1900; for (let i = 0; i < 5; i++) tree(back, ((i * 620 + pan * 0.42) % 3100) - 400, gy + 4, 0.8 + 0.35 * rnd(i), i + 3);
  back.strokeStyle = BONE; for (let i = 0; i < 80; i++) { const y = gy + 4 + i * i * 0.022, x = ((rnd(i + 3) * 2700 + pan * (0.6 + i * 0.012)) % 2700) - 380; back.lineWidth = 2 + i * 0.05; back.beginPath(); back.moveTo(x, y); back.lineTo(x + (stop ? 40 : 90) + 160 * rnd(i + 8), y); back.stroke(); }
  const d = k - catchT, jerk = stop ? Math.exp(-d * 5) * Math.sin(d * 26) : 0, bx = 1090 + 60 * Math.sin(kk * 2.2) + (stop ? 110 * outC(seg(k, catchT, catchT + 0.2)) + jerk * 30 : 0), run = kk * 3.1, s = 1.5, by = gy + 12;
  if (!stop) dust(back, t, bx + 60, by, 0.3, 1.4); else if (d < 0.7) for (let i = 0; i < 6; i++) puff(back, bx - 160 + i * 60 - d * 240, by - 20 - d * 60 * rnd(i), 70 * (1 - d / 0.7), i);
  // it waits up there, it comes down, it holds
  const f = inC(seg(k, 1.45, catchT)), wait = Math.sin(k * 9) * 14 * (1 - f);
  const hold = (c) => { if (k < 0.35) return; c.translate(mix(320, -22, f), mix(-440, -100, f) + wait - (1 - seg(k, 0.35, 0.7)) * 300); c.rotate(mix(-0.75, -0.56, f) + jerk * 0.03); crook(c, 98, 1500); };
  const face = !stop ? '>_' : k > 2.6 && k < 5.6 ? '-_-' : k > 5.6 ? '._.' : '!_';
  sheep(back, bx, by, s, { run: stop ? 0 : run, gait: stop ? 0 : 1, black: true, face, say: says(t, 'caught'), rot: stop ? 0.16 * Math.exp(-d * 2) + jerk * 0.1 : -0.05, squash: jerk, neck: hold });
  if (k < 3) flag(front, bx + 130 + 260 * Math.max(0, d - 0.3), by - 270 - Math.abs(Math.sin(run * TAU)) * 46 + 2600 * Math.pow(Math.max(0, d - 0.3), 2), 1.06, 'unlink("patients.csv")', stop ? jerk : Math.sin(run * TAU + 1), { fill: BONE, rot: 0.30 * (stop ? outB(seg(k, catchT, catchT + 0.3)) : 0) + 2.4 * Math.max(0, d - 0.3) });
  const T = (s, y, w, from) => k > from && k < 3 && type(back, s, 110, y, w, 146, { edge: 16, each: (g) => { const a = seg(k, from + g.i * 0.02, from + g.i * 0.02 + 0.12), off = inC(seg(k, 2.72, 2.86)); return a <= 0 ? { hide: 1 } : { dx: (1 - outC(a)) * -700, dy: off * 900, rot: off * (rnd(g.i) - 0.5) * 2 }; } });
  T('YOU CALL', 250, 860, 0.4); T('THE SHOTS.', 430, 860, 0.9);
  bump(t, CUT.crook + catchT, 34, 0.4); if (k > catchT) flash = Math.max(flash, 0.35 * (1 - seg(k, catchT, catchT + 0.1)));
  popup(front, k - 2.88, k >= 5.5);
}

// ---- last shot ----
const WORDS = [1.42, 1.59, 1.75, 1.92, 2.42, 2.67];   // each lands .08 later, on its knock
function endShot(t) {
  const k = t - CUT.end, z = 1.06 - 0.05 * smooth(seg(k, 0, 5)), cam = (c) => { c.translate(960, 640); c.scale(z, z); c.translate(-960, -640); }, railY = 820;
  back.save(); cam(back); dusk(back, t, { sunY: 660, spin: 0.4 + t * 0.012 });
  for (const [i, x] of [246, 590, 1400, 1720].entries()) sheep(back, x, 930, 1.04, { gait: 0, face: Math.sin(k * 1.7 + i * 1.9) > 0.55 ? '-_-' : '>_', flip: x < 960, look: Math.sin(k + i) > 0.3 ? 0.6 : 0, coat: i === 1 ? VIO : BONE, wool: i === 3 ? 0 : 1, say: says(t, `e${i}`) });
  type(back, 'CORRAL', 330, 268, 1260, 206, { edge: 24, each: (g) => { const a = seg(k, 0.38, 0.5); return a <= 0 ? { hide: 1 } : { dy: (1 - inC(a)) * -330 }; } }); back.restore();
  const tag = t - CUT.tag, sneak = tag > 0.2 ? mix(-260, 1560, seg(tag, 0.2, 1.6)) : -999;
  pup(t, 960, (railY + 6 - 640) * z + 640, 620 * z, 1, { yaw: tag > 0.3 ? mix(-36, 26, seg(tag, 0.4, 1.6)) : 0, pitch: keys(tag, [0, 0], [0.5, 9]), tilt: keys(k, [3, 0], [3.3, 9], [4.8, 0]), ears: 13 * Math.sin(Math.PI * seg(tag, 0.05, 0.45)), eyes: [shut(k, 1.4, 2.95, 4.7), shut(k, 1.4, 2.95, 4.7)], brow: keys(tag, [0, 0.2], [1.45, 0.6]), lid: keys(tag, [0, 0.4], [0.4, 0.2], [1.45, 0.5]) });
  front.save(); cam(front); railFence(front, railY, { seed: 8 });
  const board = outB(seg(k, 0.92, 1.15)); if (k > 0.92) { front.save(); front.translate(960, 868); front.rotate(Math.sin((k - 0.92) * 7) * 0.05 * Math.exp(-(k - 0.92) * 1.2)); front.scale(1, board); plank(front, -430, 22, 860, 118, 77, { grain: bone(0.8) }); front.restore(); front.save(); front.translate(960, 868); front.rotate(Math.sin((k - 0.92) * 7) * 0.05 * Math.exp(-(k - 0.92) * 1.2)); front.scale(1, board); mono(front, 'corral-term.dev', 0, 104, 80, { align: 'center', fill: INK }); front.restore(); calm.push([540, 880, 840, 140]); }
  front.restore();
  const words = WORDS, S = 'AGENTS DO THE WORK. YOU DECIDE.'; if (k > WORDS[0]) { back.save(); cam(back); calm.push([310, 280, 1300, 90]); type(back, S, 330, 352, 1260, 58, { edge: 20, each: (g) => { const w = S.slice(0, g.i).split(' ').length - 1, a = seg(k, words[w], words[w] + 0.08); return a <= 0 ? { hide: 1 } : { sx: mix(1.8, 1, outC(a)), sy: mix(1.8, 1, outC(a)) }; } }); back.restore(); }
  if (k > 3.2) { back.save(); cam(back); back.fillStyle = INK; back.fillRect(960 - 268, 376, 536, 62); mono(back, '(and get the blame)', 960, 422, 44, { align: 'center' }); back.restore(); calm[0] = [310, 280, 1300, 170]; }
  bump(t, CUT.end + 0.5, 16, 0.3); bump(t, CUT.end + 1, 10, 0.25);
  if (tag > 0.2) { const Y = 1080, S = 0.98, still = tag > 1.6; sheep(front, sneak, Y, S, { run: tag * 1.5, gait: still ? 0 : 0.35, flip: true, face: tag > 2.5 ? '._.' : '>_', black: true, look: still ? -0.5 : 0 }); const [mx, my] = mouthOf(sneak, Y, S, true); meal(front, mx, my, 0.74, 'backup.csv', 0.48 + 0.22 * outC(seg(tag, 2.46, 2.58)), still ? 0 : 0.08 * Math.sin(tag * 9)); calm.push([mx - 150, my, 300, 160]); }
  if (tag > 2.9) { fill(back, INK); for (const c of [dogL, front, pawL]) c.clearRect(0, 0, W, H); calm = []; }
}

function frame(t) {
  for (const c of [back, dogL, front, pawL]) { c.setTransform(1, 0, 0, 1, 0, 0); c.globalAlpha = 1; c.filter = 'none'; c.clearRect(0, 0, W, H); }
  shake = [0, 0]; flash = 0; calm = [];
  const order = [[0, openShot], [5.16, nameShot], [CUT.close, closeShot], [CUT.wild, liesShot], [CUT.herd, herdShot], [CUT.fence, fenceShot], [CUT.work, workShot], [CUT.fast, fastShot], [CUT.crook, crookShot], [CUT.stare, stareShot], [CUT.end, endShot]]; order.findLast(([at]) => t >= at)[1](t);
  const cap = typeof VOICE !== 'undefined' && VOICE.caps.find(([a, b]) => t >= a && t < b); if (cap) { const w = cap[2].length * 28.2 + 64, y = 1052; front.fillStyle = INK; front.fillRect(960 - w / 2, y - 52, w, 74); mono(front, cap[2], 960, y, 47, { align: 'center' }); calm.unshift([960 - w / 2, y - 52, w, 74]); }
  Print.draw([back.canvas, dogL.canvas, front.canvas, pawL.canvas], { t, boil: Math.floor(t * 8) % 97 * 0.37, flash, shake, calm });
}
