// Draws the given moments (seconds) into one contact sheet: node still.mjs out.png 1 4.8 7.2 …
import { open } from "./browser.mjs"; import { writeFileSync, mkdtempSync, rmSync } from "node:fs"; import { execFileSync } from "node:child_process"; import { tmpdir } from "node:os";
const [, , out, ...ts] = process.argv, dir = mkdtempSync(tmpdir() + "/wild-");
try {
const b = await open(), p = await b.newPage({ viewport: { width: 1920, height: 1080 } });
p.on("pageerror", (e) => console.log("ERR", e.message)); p.on("console", (m) => m.type() === "error" && console.log(m.text()));
await p.goto(new URL("scene.html", import.meta.url).href); await p.evaluate(() => ready);
const t0 = Date.now();
for (const [i, t] of ts.entries()) { const d = await p.evaluate((t) => { frame(t); return Print.canvas.toDataURL("image/jpeg", 0.92); }, +t); writeFileSync(`${dir}/${String(i).padStart(3, "0")}.jpg`, Buffer.from(d.split(",")[1], "base64")); }
console.log((Date.now() - t0) / ts.length, "ms/frame"); await b.close();
const cols = ts.length === 1 ? 1 : ts.length < 5 ? 2 : 3;
execFileSync("ffmpeg", ["-v", "error", "-y", "-i", `${dir}/%03d.jpg`, "-vf", `scale=${cols === 1 ? 1920 : cols === 2 ? 960 : 640}:-1,tile=${cols}x${Math.ceil(ts.length / cols)}`, "-frames:v", "1", out]);
} finally { rmSync(dir, { recursive: true, force: true }); }
