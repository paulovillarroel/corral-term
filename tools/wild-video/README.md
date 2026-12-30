# The wild video

A 54-second film for Corral, drawn in code: a woodcut in two inks, a flock of agents with a prompt
for a face, and a plush sheepdog, tender and serious, who only says the punchlines, in a low voice. No samples, no stock.

```bash
python voice.py                                 # script.json → out/voice/*.wav and out/voice.js
uv run --no-project sound.py out/sound.wav
node render.mjs out/corral-wild-v7.mp4
```

- `scenes.js`: the film, second by second (`CUT` has when each scene starts).
- `print.js`: the print shader and the drawing kit. The sheep are there too.
- `dog.js`: the mascot in 3D, with poses; his mouth follows the voice.
- `flock.js`: every bleat, and which sheep it belongs to: the sound plays it, the drawing opens that mouth.
- `script.json`: what he says and when; `voice.py` has Qwen3-TTS (Apache 2.0)
  say it, on this machine, in the made-up voice of `voice/dog.flac`; its first lines say what it needs.
- `sound.py`: the soundtrack, synthesized; its times follow `CUT`. `PEN` is how loud the
  sheep are; `--levels` prints how each bleat stands against the band.
- `node still.mjs out/sheet.png 5.2 7.5 28.8` draws those moments into one image.

It needs ffmpeg, uv, a Chromium from Playwright and playwright-core (`PLAYWRIGHT=path`; by default
the one in `tools/demo-video/node_modules`). It draws on the GPU through WSL's D3D12 driver.
Type: Londrina Solid and JetBrains Mono, both SIL Open Font License (`fonts/`).
Everything it makes goes to `out/`, which git ignores: the film itself is not in the repository.

The figures in `CARDS` (scenes.js) are the ones published in `site/docs/performance.html`, and each one
is played at its real length: when one changes there, change it here too.
