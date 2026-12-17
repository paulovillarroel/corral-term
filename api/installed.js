// Corral's install counter. When an installation finishes, `corral install` sends one
// anonymous ping here: the version, the system (linux or wsl), whether it is a new
// install or an update (and on an update, the version it replaced), and where it came
// from (the published package or a clone). When it stops because something required
// is missing, the ping says `stopped` and which checks failed, by the names Corral
// gives them (herdr, r, …); install.sh sends one too when it stops before Corral is
// on the machine (system macos or other, a processor that isn't x86_64, no tar) or
// when a published package doesn't check out (sha256, sha256_missing, attestation).
// `corral uninstall` sends one with kind "uninstall". The
// country comes from Vercel's geolocation of the request; the IP itself is never
// stored. CORRAL_NO_TELEMETRY=1, DO_NOT_TRACK=1 or `corral config telemetry off`
// stop the ping.
//
// Each ping is one tiny file in a private Vercel Blob store, and its name carries the
// data, so counting only lists names:
//   installs/<day>/<country>-<system>-<kind>-<source>-<version>[-<extra>]-<random>.json
// <extra> is the version an update replaced (Corral 0.1.17 and later), or a stop's
// failed checks joined by "+". Older pings have none; the random suffix never reads
// as a version (it has no dots) and stops always carry their list, so every name
// counts right.
//
// Since Corral 0.1.20 an install, update or stop also says where Corral runs, in
// categories that name no person, machine or path: the agent (claude, codex, agy,
// gemini, opencode, none, other), the Ubuntu or Debian release (noble, bookworm…), herdr's
// version, R's major version and whether uv is there. They go in one more segment,
// e_<agent>_<release>_<herdr>_<r>_<python>, which older names never have; each value
// is checked here against a list or a pattern, so nothing else can get in. An
// uninstall says only what every ping says (kind "uninstall").
//
// Since Corral 0.1.23 an install or update also says which of the R packages it
// installs by itself didn't go in (httpgd, nanoparquet, duckdb), so the project sees
// where installs on Linux get stuck: f_<package>[+<package>…], only those three names.
//
// A ping must have exactly that shape, or nothing is stored: a POST that isn't JSON,
// is over 2 KB, lacks a field or carries a value outside its list or pattern gets a
// 400 and never reaches the Blob store. Optional fields a real client may send
// imperfectly (an update's `from`) are left out instead. Unknown fields are ignored,
// so a newer client still counts. On top of this, a Vercel Firewall rule (in the
// project's settings, not in this repository) limits how many POSTs one address can
// send here in a few minutes; one install sends one.
//
// Since Corral 0.3.14, opening the workspace also sends, once a week at most, a ping
// with kind "active" that says an installation is in use: the version, the system, how
// long ago Corral was first installed there (week, month, quarter, older, or unknown) and on how
// many days of the week before the workspace was opened (0 to 7, left out when Corral
// didn't note them all). It carries no identifier: each installation sends one a week,
// so a week's pings count the installations in use. It is stored apart, under active/,
// and the same switches stop it. The names and their checks are in api/_names.js.
//
// GET /api/installed?token=STATS_TOKEN returns the totals; `updates` counts each
// "<from> -> <version>" ("unknown" when the ping didn't say), `missing` how many
// stops each check caused, agent, distro, herdr, r and python the pings that said
// where Corral runs, and r_failed how many installs each R package failed in; active,
// by week (its Monday, in UTC), how many installations were in use, and on what.
import { put, list } from "@vercel/blob";
import { timingSafeEqual } from "node:crypto";
import { VERSION, ENV, pingName, activeName, tallyActive } from "./_names.js";

const MAX_BODY = 2048;

const sameToken = (given, token) => {
  const a = Buffer.from(String(given || "")), b = Buffer.from(token);
  return a.length === b.length && timingSafeEqual(a, b);
};

export default async function handler(req, res) {
  if (req.method === "POST") {
    const type = String(req.headers["content-type"] || "");
    if (!type.startsWith("application/json") || Number(req.headers["content-length"] || 0) > MAX_BODY) {
      res.status(400).end();
      return;
    }
    let body;
    try {
      body = typeof req.body === "string" ? JSON.parse(req.body) : req.body;
    } catch (e) {
      body = null;
    }
    const country = String(req.headers["x-vercel-ip-country"] || "XX").slice(0, 2).toUpperCase().replace(/[^A-Z]/g, "X");
    const day = new Date().toISOString().slice(0, 10);
    const name = body && body.kind === "active" ? activeName(body, country, day) : pingName(body, country, day);
    if (!name) {
      res.status(400).end();
      return;
    }
    await put(name, "{}", {
      access: "private",
      addRandomSuffix: true,
      contentType: "application/json",
    });
    res.status(204).end();
    return;
  }

  if (req.method === "GET") {
    const token = process.env.STATS_TOKEN;
    if (!token || !sameToken(req.query.token, token)) {
      res.status(404).end();
      return;
    }
    const counts = { total: 0, country: {}, system: {}, kind: {}, source: {}, version: {}, updates: {}, missing: {},
      agent: {}, distro: {}, herdr: {}, r: {}, python: {}, r_failed: {}, day: {} };
    const add = (group, key) => { counts[group][key] = (counts[group][key] || 0) + 1; };
    let cursor;
    do {
      const page = await list({ prefix: "installs/", cursor, limit: 1000 });
      for (const blob of page.blobs) {
        const [, day, name] = blob.pathname.split("/");
        const [country, system, kind, source, version, ...rest] = name.split("-");
        const sixth = rest[0];
        const env = rest.find((r) => r.startsWith("e_"));
        if (env) env.slice(2).split("_").forEach((v, i) => ENV[i] && add(ENV[i], v));
        const failed = rest.find((r) => r.startsWith("f_"));
        if (failed) failed.slice(2).split("+").forEach((p) => add("r_failed", p));
        counts.total += 1;
        add("day", day);
        add("country", country);
        add("system", system);
        add("kind", kind);
        add("source", source);
        add("version", version);
        if (kind === "update") add("updates", `${VERSION.test(sixth || "") ? sixth : "unknown"} -> ${version}`);
        if (kind === "stopped") for (const m of (sixth || "other").split("+")) add("missing", m);
      }
      cursor = page.hasMore ? page.cursor : undefined;
    } while (cursor);
    const active = [];
    do {
      const page = await list({ prefix: "active/", cursor, limit: 1000 });
      active.push(...page.blobs.map((b) => b.pathname));
      cursor = page.hasMore ? page.cursor : undefined;
    } while (cursor);
    counts.active = tallyActive(active);
    res.setHeader("Cache-Control", "no-store");
    res.status(200).json(counts);
    return;
  }

  res.setHeader("Allow", "GET, POST");
  res.status(405).end();
}
