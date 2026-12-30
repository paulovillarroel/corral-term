"""The dog's voice: script.json said by Qwen3-TTS (Apache 2.0), on this machine. The voice was made up
from a description, it is nobody's: voice/dog.flac, "soft, low, sleepy and laid back, a hint of
irony, like he is lying on a couch". Every line is tried a few times; `take` in script.json picks one.

    python voice.py            the takes in the script, plus out/voice.js (his mouth, the captions)
    python voice.py --takes [family no …]    every take of all the lines, or of those, in out/takes/, to choose from

Needs an NVIDIA card with 6 GB free, and: pip install qwen-tts soundfile scipy"""
import json, pathlib, sys
import numpy as np, soundfile as sf
LINES, TAKES, FPS = json.load(open("script.json")), 5, 24
takes, out = pathlib.Path("out/takes"), pathlib.Path("out/voice")
for d in (takes, out): d.mkdir(parents=True, exist_ok=True)

def record(ids):
    import torch
    from qwen_tts import Qwen3TTSModel
    m = Qwen3TTSModel.from_pretrained("Qwen/Qwen3-TTS-12Hz-1.7B-Base", device_map="cuda:0", dtype=torch.bfloat16, attn_implementation="sdpa")
    who = m.create_voice_clone_prompt(ref_audio=sf.read("voice/dog.flac", dtype="float32"), ref_text=open("voice/dog.txt").read().strip())
    for n in range(TAKES):
        for l in [l for l in LINES if not ids or l['id'] in ids]:   # one at a time: all together they do not fit in 8 GB, and it crawls
            torch.manual_seed(100 + n); w, sr = m.generate_voice_clone(text=l["say"], language="English", voice_clone_prompt=who, max_new_tokens=75)   # six seconds: a short line can forget to stop
            sf.write(takes / f"{l['id']}-{n}.wav", np.asarray(w[0], dtype="float32"), sr)

if "--takes" in sys.argv: record([a for a in sys.argv[1:] if a[0] != "-"]); sys.exit()   # to listen to, and then choose
missing = [l["id"] for l in LINES if not (takes / f"{l['id']}-{l.get('take', 0)}.wav").exists()]
if missing: record(missing)
mouth, caps = np.zeros(int((LINES[-1]["at"] + 6) * FPS)), []
for i, l in enumerate(LINES):
    x, sr = sf.read(takes / f"{l['id']}-{l.get('take', 0)}.wav", dtype="float32"); peak = np.max(np.abs(x)); loud = np.where(np.abs(x) > .035 * peak)[0]
    x = x[max(0, loud[0] - int(.03 * sr)): loud[-1] + int(.12 * sr)]; x = x * np.minimum(1, (len(x) - np.arange(len(x))) / (.08 * sr)) / peak * .9; sf.write(out / f"{l['id']}.wav", x, sr)
    end = l["at"] + len(x) / sr; gap = LINES[i + 1]["at"] - end if i + 1 < len(LINES) else 9; print(f"{l['id']:7} {l['at']:6.2f} – {end:6.2f}  ({len(x) / sr:.2f} s){'  OVERLAP' if gap < .1 else ''}  {l['say']}")
    for n in range(int(l["at"] * FPS), int(end * FPS) + 2):   # one value a frame: the loudness around it
        a = int((n / FPS - l["at"] - .02) * sr); w = x[max(0, a): max(0, a + int(.055 * sr))]
        if len(w): mouth[n] = max(mouth[n], np.sqrt((w ** 2).mean()) / .9)
    if "cap" in l: caps.append([l["at"], round(end + .3, 2), l["cap"]])
mouth = np.clip(mouth / .30, 0, 1) ** .8
pathlib.Path("out/voice.js").write_text(f"const VOICE = {json.dumps({'mouth': [round(float(m), 2) for m in mouth], 'caps': caps})};\n")
