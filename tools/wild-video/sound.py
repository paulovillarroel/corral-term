# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy", "scipy"]
# ///
"""The film's sound, all of it made here: an upright bass, finger snaps, brushes, a low reed, the
bleats, and on top the dog's voice (voice.py), which the rest makes room for. No samples.
Times are the film's (scenes.js, CUT); `OFF` moves a part written in its own time."""
import json, sys, wave
import numpy as np
from scipy.signal import lfilter, butter, fftconvolve, resample_poly
from scipy.io import wavfile

SR, END, OFF = 44100, 54.5, 0.0
PEN = .46   # how loud the sheep are
rng = np.random.default_rng(7)
N = int(SR * END)
dry, wet, pen = np.zeros((N, 2)), np.zeros((N, 2)), np.zeros((N, 2))   # the band, its room, and the sheep on their own
NOTE = {n: i for i, n in enumerate("C C# D D# E F F# G G# A A# B".split())}
hz = lambda s: 440 * 2 ** ((NOTE[s[:-1]] + 12 * (int(s[-1]) + 1) - 69) / 12)
T = lambda d: np.arange(int(d * SR)) / SR

def put(x, at, gain=1.0, pan=0.0, send=0.2):
    i = int((at + OFF) * SR); x = x[: max(0, N - i)]
    s = np.stack([x * np.cos((pan + 1) * np.pi / 4), x * np.sin((pan + 1) * np.pi / 4)], 1) * gain * 1.2
    dry[i:i + len(x)] += s; wet[i:i + len(x)] += s * send
def sheep(x, at, gain=1.0, pan=0.0, send=0.2):
    i = int((at + OFF) * SR); x = x[: max(0, N - i)]; s = np.stack([x * np.cos((pan + 1) * np.pi / 4), x * np.sin((pan + 1) * np.pi / 4)], 1) * gain
    pen[i:i + len(x)] += s; wet[i:i + len(x)] += s * send * .5
def band(x, lo, hi, order=2):
    return lfilter(*butter(order, [lo / (SR / 2), hi / (SR / 2)], "band"), x)
def low(x, f, order=2): return lfilter(*butter(order, f / (SR / 2)), x)
def high(x, f, order=2): return lfilter(*butter(order, f / (SR / 2), "high"), x)
noise = lambda d: rng.standard_normal(int(d * SR))

def tom(f=110, d=.4, slap=.5):
    t = T(d); return np.tanh(1.6 * np.sin(2 * np.pi * (f * t + f * .5 * (1 - np.exp(-t * 26)) / 26))) * np.exp(-t * 9) + slap * band(noise(d), 300, 2400) * np.exp(-t * 60)
def pluck(f, d=1.2, bright=0.6, damp=0.996, trem=0.0, twang=0.0):
    n = int(SR / f); burst = np.zeros(int(d * SR)); e = rng.uniform(-1, 1, n); e = low(e, 1200 + 9000 * bright, 1); burst[:n] = e
    k = max(1, int(n * 0.13)); burst[k:] -= 0.7 * np.concatenate([burst[:-k]])  # picked near the bridge
    a = np.zeros(n + 2); a[0] = 1; a[n] = -damp * (0.5 + 0.22 * bright); a[n + 1] = -damp * (0.5 - 0.22 * bright)
    y = lfilter([1.0], a, burst); y /= np.max(np.abs(y)) + 1e-9
    t = T(d)[: len(y)]
    if twang: y = np.tanh(y * (1 + 3 * twang)) * 0.8
    if trem: y *= 1 - trem * (0.5 + 0.5 * np.sin(2 * np.pi * 7.2 * t))
    return y * np.minimum(1, (d - t) * 12)
def upright(f, d=.62, g=1.0):
    """An upright bass, close to the microphone: the string, the box, a bit of finger."""
    t = T(d); s = low(pluck(f, d, .30, .994), 1100)[: len(t)]; s = s / (np.max(np.abs(s)) + 1e-9)
    return g * (.75 * s + .62 * np.sin(2 * np.pi * f * t) * np.exp(-t * 3.6) + .10 * band(noise(d), 500, 1800) * np.exp(-t * 90)) * np.minimum(1, (d - t) * 22)
def snap(d=.22):
    t = T(d); e = np.exp(-t * 85) + .55 * np.where(t > .009, np.exp(-(t - .009) * 60), 0)
    return (band(noise(d), 1700, 4200) + .8 * band(noise(d), 900, 1500)) * e * 1.5
def brush(d=.2, hard=.3):
    t = T(d); return high(noise(d), 3200) * (np.sin(np.pi * np.minimum(1, t / d)) ** 1.5 * (1 - hard) + hard * np.exp(-t * 40)) * .5
def cymbal(d=1.6):
    t = T(d); return high(noise(d), 4800) * np.exp(-t * 3.4) * .6 + sum(np.sin(2 * np.pi * f * t) for f in (3170, 4230, 5310, 6890)) * np.exp(-t * 5) * .05
def reed(seq):
    """A low reed that has seen things."""
    out = []; last = None
    for name, d in seq:
        n = int(d * SR); t = np.arange(n) / SR
        if not name: out.append(np.zeros(n)); last = None; continue
        f0 = hz(name); f = f0 * (1 + ((last or f0 * .94) / f0 - 1) * np.exp(-t * 34)) * (1 + .006 * np.sin(2 * np.pi * 5.2 * t) * np.clip(t * 5 - 1, 0, 1)); last = f0; ph = 2 * np.pi * np.cumsum(f) / SR
        x = sum(np.sin(h * ph) / h ** .8 * np.exp(-((h * f0 - 520) / 900) ** 2) for h in range(1, 14)); x = np.tanh(1.3 * x) + .05 * band(noise(d + .01)[:n], 800, 4000)
        out.append(x * np.minimum(1, t / .03) * np.minimum(1, np.maximum(0, n / SR - t) / .05) * (.78 + .22 * np.exp(-t * 7)))
    return np.concatenate(out)
def crunch(d=.13):
    t = T(d); g = np.repeat(rng.uniform(0, 1, int(d * 190) + 1) ** 2, int(SR / 190) + 1)[: len(t)]; return band(noise(d), 900, 5200) * g * np.exp(-t * 17) * 2.2 + low(noise(d), 500) * np.exp(-t * 45) * .8
def stomp(f=62, d=0.42, dirt=0.35):
    t = T(d); y = np.sin(2 * np.pi * (f * t + 34 * (1 - np.exp(-t * 34)) / 34 * 1.6)) * np.exp(-t * 11)
    return np.tanh(1.8 * y) + dirt * low(noise(d), 900) * np.exp(-t * 34)
def wood(f=310, d=0.3):
    t = T(d); return (np.sin(2 * np.pi * f * t) * np.exp(-t * 30) + .6 * np.sin(2 * np.pi * f * 2.62 * t) * np.exp(-t * 48) + .8 * band(noise(d), 500, 3000) * np.exp(-t * 70))
def boom(d=2.2):
    t = T(d); y = np.sin(2 * np.pi * (36 * t + 90 * (1 - np.exp(-t * 9)) / 9)) * np.exp(-t * 2.4) * 1.3
    return np.tanh(1.6 * y) + .8 * low(noise(d), 500) * np.exp(-t * 9) + .5 * noise(d) * np.exp(-t * 60)
def whoosh(d, lo, hi, peak=.6):
    t = T(d) / d; x = noise(d); y = np.zeros(len(t)); n = 24
    for i in range(n):  # a band that climbs
        w = np.exp(-((t * n - i) ** 2) / 1.6); f = lo * (hi / lo) ** (i / n); y += band(x, f * .75, f * 1.35, 1) * w
    return y * np.where(t < peak, (t / peak) ** 2, ((1 - t) / (1 - peak)) ** 1.5)
def formants(x, bands):
    return sum(g * band(x, f * (1 - w), f * (1 + w), 2) for f, w, g in bands)
def baa(f=290, d=.62, wob=8.6, rise=0.0):
    """A bleat: a buzzing voice that shakes, 'm' first and then 'eh'. `rise` bends it up at the end, as in a
    question."""
    t = T(d); env = np.minimum(1, t / .03) * np.minimum(1, (d - t) / .12) ** 1.2; shake = np.sin(2 * np.pi * wob * t + .6 * np.sin(2 * np.pi * 2.3 * t)) * np.clip(t / .12, 0, 1)
    pitch = f * (1 + .12 * np.sin(np.pi * np.minimum(1, t / d * 1.25)) - .12 * t / d + rise * (t / d) ** 2 + .045 * shake)
    ph = np.cumsum(pitch) / SR; buzz = 2 * (ph % 1) - 1 + .22 * noise(d)[: len(t)]; k = (f / 290) ** .35   # a smaller sheep has a smaller throat
    y = formants(buzz, [(620 * k, .22, 1.0), (1750 * k, .16, .95), (2650 * k, .14, .6)]); m = low(buzz, 420) * .5; o = np.clip((t - .035) / .07, 0, 1)
    y = (m * (1 - o) + y * o) * env * (.58 + .42 * shake); return y / (np.max(np.abs(y)) + 1e-9)

# ---- a night in the field: a bit of wind, crickets ----
for a, b, g in [(0, 5.12, .20), (46, 53.9, .10), (39.1, 42.98, .24)]:
    d = b - a; t = T(d); w = band(noise(d), 180, 620, 1) * (.55 + .45 * np.sin(2 * np.pi * .23 * t + 1)); put(w * np.minimum(1, t / .8) * np.minimum(1, (d - t) / .03), a, g, 0, .1)
for a, b, f, p in ((1.35, 5.1, 4300, -.7), (1.6, 5.1, 3850, .8), (39.3, 42.9, 4300, -.6)):
    at = a
    while at < b - .3: t = T(.16); put(np.sin(2 * np.pi * f * t) * (np.sin(2 * np.pi * 31 * t) > 0) * np.sin(np.pi * t / .16), at, .028, p, .5); at += .62 + .5 * rng.uniform()

# ---- 0–5.1: four bites, and patients.csv is gone ----
for i, at in enumerate((.125, .4167, .75, 1.0417)):   # each one bigger, each one lower
    put(crunch(.20), at, 1.5 + .15 * i, .3 - .15 * i, .25); put(crunch(.16), at + .012, 1.1, -.3, .25); put(boom(.7), at, .55 + .15 * i, 0, .2); put(stomp(88 - 9 * i, .3, .7), at, .9, 0, .2)
    [put(crunch(.06), at + .10 + .06 * n, .30, .4, .2) for n in range(3)]
for i in range(4): put(crunch(.07), 1.18 + .11 * i, .40 - .05 * i, .35, .2)                          # the corner with the name on it
put(low(noise(.1), 420) * np.hanning(int(.1 * SR)), 1.66, 1.2, .35, .2)                             # gulp
for at, n in ((2.9, 24), (3.6, 28)):   # what the agent has to say
    [put(wood(900, .04), at + i * .019, .07, .3, .1) for i in range(n)]
put(boom(.9), 4.49, .85, 0, .3); put(upright(hz("E1"), .6), 4.49, .6, 0, .2)
# ---- 5.5–8: the name, and somebody's coat ----
OFF = -1.5
put(whoosh(.36, 2600, 220, .95), 6.64, 1.1, 0, .2);
put(boom(1.8), 7.0, 1.2, 0, .4); put(wood(120, .5), 7.0, 1.0, 0, .4); put(low(noise(.18), 1400) * np.exp(-T(.18) * 26), 7.01, .9, .5, .2)
for at in (7.5, 8.0): put(stomp(), at, .8, 0, .25); put(tom(120, .3), at, .45, 0, .3)
# ---- the tune: a bass that walks, fingers that snap, brushes ----
WALK = "A1 C2 D2 D#2 E2 D2 C2 B1 A1 E2 G2 F#2 F2 D2 E2 G#1".split()
def tune(a, b, bass=.80, snaps=.55, brushes=.20, kick=.42):
    for n in range(int(round((b - a) / .5))):
        at = a + n * .5; q = int(round((at + OFF) / .5)) - 16   # counted from the film's own clock: the walk never skips a step at a cut
        put(upright(hz(WALK[q % 16])), at, bass, -.05, .10)
        if q % 4 == 3: put(upright(hz(WALK[(q + 1) % 16]) * 2 ** (-1 / 12), .2), at + .333, bass * .55, -.05, .10)   # leaning into the next one
        if q % 2: put(snap(), at, snaps, .25, .45); put(snap(), at + .006, snaps * .6, -.35, .45)
        else: put(stomp(58, .3, .1), at, kick, 0, .08)
        put(brush(.3), at, brushes, .3, .15); put(brush(.09, .9), at + .333, brushes * .9, .3, .15)
LICK = [(None, .333), ("A2", .167), ("C3", .333), ("D3", .167), ("D#3", .5), ("D3", .333), ("C3", .167), ("A2", .5), (None, 1.0), ("G2", .167), ("G#2", .333)]
def lick(at, g=.30, seq=LICK): put(reed(seq), at, g, -.3, .35)
# 8–11: his condolences
OFF = 0; tune(8, 11, .70, .48, .18, .4); put(stomp(), 8.0, .9); [put(tom(150 - 14 * i, .2), 8.06 + .25 * i, .5, -.3, .2) for i in range(4)]
# 11–15: data lies
tune(11, 15, .80); put(stomp(54, .5, .6), 11.5, 1.1, 0, .3); put(boom(.8), 11.5, .5)
put(wood(330, .15), 12.0, .8, .4, .3); put(wood(330, .15), 12.125, .6, .5, .3)                      # nailed
put(high(noise(.12), 2400) * np.exp(-T(.12) * 30), 13.0, .5, .5, .3); put(whoosh(.35, 1800, 300, .3), 13.0, .5, .4, .2); put(tom(170, .25), 13.14, .55, .3, .3); put(tom(160, .25), 13.6, .3, .3, .3)
# ---- 15–19: the flock ----
tune(15, 19, .85, .60, .26, .6); lick(15, .34); put(boom(.9), 15.5, .5)
d = 3.75; t = T(d); put(low(noise(d), 130, 3) * 2.4 * np.clip((t - .2) / .9, 0, 1) * np.clip((d - t) / .5, 0, 1), 15.2, .95, 0, .1)
for i in range(215):
    at = 15.55 + 3.3 * i / 215 + rng.uniform(0, .02); put(stomp(rng.uniform(70, 135), .12, .7), at, .18 * min(1, (at - 15.4) / .8), rng.uniform(-.9, .9), .1)
for i in range(24): put(tom([120, 96, 84][i % 3], .2, .4), 15 + i * .16667, .20 + .008 * i, -.5 + .5 * (i % 3), .2)
# ---- 19–23: the fence, a post to a half beat ----
for i in range(6): put(stomp(74 - i * 2, .4, .8), 19 + i * .25, 1.0, -.7 + .28 * i, .25); put(wood(150 + 14 * i, .3), 19 + i * .25, .8, -.7 + .28 * i, .35); put(upright(hz(["A1", "C2", "D2", "D#2", "E2", "G2"][i]), .3), 19 + i * .25, .5, 0, .1)
for at, f in ((20.5, 420), (20.75, 360)): put(wood(f, .3), at, 1.0, 0, .4); put(stomp(), at, .7)
for i in range(5): put(low(noise(.12), 700) * np.hanning(int(.12 * SR)), 20.0 + i * .14, .7, -.6 + .3 * i, .1)
put(boom(1.2), 21.0, .9); put(upright(hz("A1"), 1.2), 21.0, .7, 0, .2); put(reed([("A2", .5)]), 21.0, .30, -.3, .4)
tune(21.5, 23, .66, .45, .18, .3)
# ---- 23–27: they do the work: a note for each month, as its dot appears ----
tune(23, 27, .72, .50, .20, .36)
for i, n in enumerate("A2 C3 B2 D3 E3 D3 G3 A3 G3 C4 D4 E4".split()): put(upright(hz(n), .5), 23 + (i + 1) / 6, .52, -.8 + i * .145, .3)
put(whoosh(.18, 900, 3000, .7), 24.86, .5, .7, .2); put(wood(420, .2), 25.0, .5, .7, .3)
# ---- 27–37: how fast, with the times at their real length ----
tune(27, 37, .76, .50, .20, .45); lick(32, .16)
for at in (27, 29.5, 32, 34.5): put(tom(78, .5), at, .8, 0, .25)
put(whoosh(.3, 500, 4200, .25), 27.25, 1.2, .5, .2)                                    # off it goes
for i in range(11): put(wood(900 + 20 * i, .05), 27.25 + i * .0464, .34, .2, .1)       # the stopwatch
put(wood(520, .3), 27.76, .9, 0, .4); put(stomp(), 27.76, .8)
t = T(.8); put(stomp(58, .5, .4), 30.0, 1.1, .4, .2); put(np.sin(2 * np.pi * (120 * t + 7 * np.sin(2 * np.pi * 8 * t) * np.exp(-t * 5))) * np.exp(-t * 5), 30.02, .32, .4, .3)
put(snap(), 32.5, 1.0, -.5, .3); put(snap(), 32.508, 1.0, .5, .3); put(wood(520, .3), 32.55, .7, 0, .4)      # 8 ms apart
for i in range(7): put(wood(260 + 60 * ((i * 3) % 7), .1), 34.58 + i * .06, .22, -.7 + .23 * i, .2)
for i in range(7): put(wood(280 + 50 * i, .25), 35.0 + i * .033 / 6, .42, -.7 + .23 * i, .3)                 # seven knocks in 33 ms
put(stomp(), 35.04, .6)
# ---- 37–43: you call the shots; at the crook, the band stops ----
tune(37, 39, .88, .60, .26, .6); put(reed([(None, .333), ("A2", .167), ("C3", .333), ("D3", .167), ("D#3", .5), ("E3", .4)]), 37.0, .34, -.3, .35)
for i in range(12): put(tom([120, 96, 84][i % 3], .2, .4), 37 + i * .16667, .24, -.5 + .5 * (i % 3), .2)
put(whoosh(.4, 300, 900, .6), 37.4, .5, .8, .1); put(whoosh(.55, 400, 2600, .8), 38.46, 1.1, .5, .2)
put(wood(240, .35), 38.99, 1.3, 0, .5); put(wood(520, .2), 39.0, .7, 0, .5); put(boom(.8), 39.0, .8)
put(stomp(), 40.0, .5); put(wood(520, .2), 39.99, .4, 0, .3)                                                 # the question
for i in range(4): put(snap(), 40.5 + i * .5, .34, .3 * (i % 2 * 2 - 1), .5)
put(high(noise(.03), 1500) * np.exp(-T(.03) * 200), 42.5, .8, 0, .1); put(wood(700, .08), 42.5, .4)           # n
put(boom(1.2), 43.0, .9, 0, .3); put(boom(1.6), 43.5, 1.1, 0, .4); put(wood(170, .4), 43.5, .9, 0, .4)
# ---- 46–54.5: CORRAL ----
tune(46, 51, .76, .50, .20, .42); put(boom(1.0), 46.5, .7); put(stomp(), 46.5, .7)
put(wood(280, .3), 47.0, .7, 0, .4); put(stomp(), 47.0, .5)
for i, at in enumerate((47.5, 47.667, 47.833, 48.0, 48.5, 48.75)): put(wood(300 + 24 * i, .16), at, .42, -.6 + .24 * i, .3)          # word by word
for i, n in enumerate(["E2", "D#2", "D2", "C#2", "C2"]): put(upright(hz(n), .22), 51.25 + i * .25, .55, -.7 + .2 * i, .2)       # somebody, with a backup
put(crunch(.16), 53.5, 1.0, .5, .3)                                                                                         # the last bite
# ---- the sheep: flock.js says who, when and how; scenes.js opens that same mouth ----
js = open("flock.js").read(); SAID = json.loads(js[js.index("= [") + 2: js.rindex("]") + 1])
for at, who, f, d, g, p, up in SAID: sheep(baa(f, d, rng.uniform(7, 10), up), at, g, p, .3)

# ---- the room, then out ----
d = 1.9; t = T(d); ir = np.stack([band(noise(d), 200, 5200, 1) * np.exp(-t * 3.6) for _ in "lr"], 1); ir /= np.sqrt((ir ** 2).sum(0))
room = np.stack([fftconvolve(wet[:, c], ir[:, c])[:N] for c in (0, 1)], 1)
gate = np.ones(N)
for a, b in ((5.12, 5.17), (53.9, END)): gate[int(a * SR): int(b * SR)] = 0
music = np.tanh((dry + .75 * room) * gate[:, None] * .80) * .50
# ---- the voice: close, warm, nobody raises it; the band steps back when he talks
voice = np.zeros(N)
for l in json.load(open("script.json")):
    sr, x = wavfile.read(f"out/voice/{l['id']}.wav"); x = resample_poly(x / 32768, 147, 80); x = high(x, 65); x = x + .55 * low(x, 210) + .16 * high(x, 3000); x /= np.sqrt((x[np.abs(x) > .02] ** 2).mean()); i = int(l["at"] * SR); voice[i: i + len(x)] += np.tanh(.62 * x) * .235 * l.get("gain", 1)
env = np.clip(fftconvolve((np.abs(voice) > .012).astype(float), np.hanning(int(.30 * SR)) / (.15 * SR), "same") * 1.6, 0, 1)
small = fftconvolve(voice, ir[:, 0] * np.exp(-np.arange(len(ir)) / SR * 6))[:N] * .10
loud = np.clip(fftconvolve(np.abs(pen).sum(1), np.hanning(int(.12 * SR)) / (.06 * SR), "same") * 2.2, 0, 1)   # it steps back a little for the sheep too
mixd = np.tanh((music * ((1 - .60 * env) * (1 - .30 * loud))[:, None] + np.tanh(pen * gate[:, None] * 1.3) * PEN * (1 - .55 * env)[:, None] + (voice + small)[:, None] * 1.45) * 1.45) * .70
if "--levels" in sys.argv:   # how the sheep stand against the band where the ear is keenest, bleat by bleat
    ear = lambda x: np.sqrt((band(x.mean(1), 350, 4500) ** 2).mean() + 1e-9)
    for at, _, _, d, *_ in SAID: a, b = int(at * SR), int((at + d) * SR); print(f"{at:.2f}:{20 * np.log10(ear(np.tanh(pen[a:b] * 1.3) * PEN) / ear(music[a:b] * (1 - .30 * loud[a:b])[:, None])):+.0f}", end="  ")
    print()
with wave.open(next((a for a in sys.argv[1:] if a[0] != "-"), "out/sound.wav"), "wb") as w:
    w.setnchannels(2); w.setsampwidth(2); w.setframerate(SR); w.writeframes((mixd * 32767).astype("<i2").tobytes())
