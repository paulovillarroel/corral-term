// The dog of the site, in the poses of the presentation video: the same plush dog, tender and
// serious, drawn by the video's own dog.js (tools/wild-video). Writes the layers as PNG; dog.py
// crops them for the site.
//
//     node tools/site-art/dog.mjs /tmp/dog && uv run tools/site-art/dog.py /tmp/dog
//
// WILD is the video's folder, when it is somewhere else.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
const out = resolve(process.argv[2] || "dog"), wild = resolve(process.env.WILD || fileURLToPath(new URL("../wild-video", import.meta.url)));
const { open } = await import(pathToFileURL(wild + "/browser.mjs").href);
const POSES = {
  hero: { yaw: 21, pitch: 3, tilt: -3, brow: 0.3, lid: 0.42 },   // what the black sheep asks reaches him
  end: { yaw: 25, pitch: 9, brow: 0.6, lid: 0.5 },               // he can see it
};
mkdirSync(out, { recursive: true });
const b = await open(), p = await b.newPage();
p.on("pageerror", (e) => { console.error(e.message); process.exitCode = 1; });
await p.setContent("<!doctype html>"); await p.addScriptTag({ content: readFileSync(wild + "/dog.js", "utf8") + ";window.D = DogGL;" });
const save = async (name, call) => writeFileSync(`${out}/${name}.png`, Buffer.from((await p.evaluate(call)).split(",")[1], "base64"));
for (const [k, pose] of Object.entries(POSES)) {
  await save(k, `D.head(${JSON.stringify(pose)}).toDataURL()`);
  await save(k + "-blink", `D.head(${JSON.stringify({ ...pose, eyes: [0, 0] })}).toDataURL()`);
}
await save("paws", "D.paws({}).toDataURL()");
writeFileSync(out + "/geometry.json", JSON.stringify(await p.evaluate(() => ({ w: D.W, h: D.H, edge: D.edge, centre: D.centre }))));
await b.close();
