// Draws the film and joins it with its sound: node render.mjs [out.mp4] [from] [to]
import { open } from "./browser.mjs"; import { mkdtempSync, rmSync, writeFileSync } from "node:fs"; import { spawnSync } from "node:child_process"; import { tmpdir } from "node:os";
const [, , out = "out/corral-wild.mp4", from = "0", to = "54.5"] = process.argv, FPS = 24, WORKERS = 4;
const a = Math.round(+from * FPS), n = Math.round(+to * FPS) - a, dir = mkdtempSync(tmpdir() + "/wild-"); let next = 0, bad = 0, code = 1; const t0 = Date.now();
try {
const done = await Promise.allSettled([...Array(WORKERS)].map(async () => {
  const b = await open(); try {
  const p = await b.newPage({ viewport: { width: 1920, height: 1080 } }); p.on("pageerror", (e) => { bad++; console.log("ERR", e.message); });
  await p.goto(new URL("scene.html", import.meta.url).href); await p.evaluate(() => ready);
  while (next < n) { const i = next++; const d = await p.evaluate((t) => { frame(t); return Print.canvas.toDataURL("image/jpeg", 0.95); }, (a + i) / FPS); writeFileSync(`${dir}/${String(i).padStart(5, "0")}.jpg`, Buffer.from(d.split(",")[1], "base64")); }
  } catch (e) { next = n; throw e; } finally { await b.close(); }   // one fails, the others stop
}));
const broke = done.find((d) => d.status === "rejected"); if (broke) throw broke.reason;
console.log(n, "frames in", ((Date.now() - t0) / 1000).toFixed(1), "s,", bad, "errors");
const r = spawnSync("ffmpeg", ["-v", "error", "-y", "-framerate", String(FPS), "-i", `${dir}/%05d.jpg`, "-ss", from, "-t", String(n / FPS), "-i", "out/sound.wav", "-c:v", "libx264", "-preset", "medium", "-crf", "25", "-maxrate", "9M", "-bufsize", "9M", "-tune", "animation", "-pix_fmt", "yuv420p", "-color_range", "tv", "-vf", "scale=in_range=pc:out_range=tv", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", out], { stdio: "inherit" });
if (r.error || r.signal) console.log("ffmpeg:", r.error?.message ?? r.signal);
code = r.status === 0 && !bad ? 0 : 1;
} catch (e) { console.log("ERR", e.message); } finally { rmSync(dir, { recursive: true, force: true }); }
process.exit(code);
