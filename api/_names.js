// The names api/installed.js stores pings under, and the checks that decide them, apart
// from Vercel's storage so their tests (api/_names.test.js, in the Tests workflow) need
// nothing installed. Vercel makes no endpoint of a file in api/ whose name starts with "_".

export const VERSION = /^\d{1,3}\.\d{1,3}\.\d{1,3}$/;
// The checks a stop can name: corral install's required ones, then install.sh's.
const CHECKS = ["herdr", "herdr_old", "r", "r_packages", "folder", "other", "system", "arch", "basics",
  "sha256", "sha256_missing", "attestation"];
const AGENTS = ["claude", "codex", "agy", "gemini", "opencode", "none", "other"];
export const ENV = ["agent", "distro", "herdr", "r", "python"];
// The R packages an install puts in by itself and can report as failed.
const R_PACKAGES = ["httpgd", "nanoparquet", "duckdb"];
const one = (value, allowed) => typeof value === "string" && allowed.includes(value);
const like = (value, pattern) => typeof value === "string" && pattern.test(value);

// The Blob name for a ping, or null when it isn't shaped like one a Corral client sends.
export function pingName(body, country, day) {
  if (!body || typeof body !== "object" || Array.isArray(body)) return null;
  const { kind, system, source, version } = body;
  if (!one(kind, ["new", "update", "stopped", "uninstall"])) return null;
  if (!one(system, ["linux", "wsl", "macos", "other"])) return null;
  if (!one(source, ["release", "clone"])) return null;
  // install.sh doesn't know the version when it stops before downloading Corral.
  if (!(like(version, VERSION) || (version === "unknown" && kind === "stopped"))) return null;
  let extra = "";
  if (kind === "update" && like(body.from, VERSION)) extra = `-${body.from}`;
  // Optional, like `from`: left out unless it is a short list of known names.
  if ((kind === "new" || kind === "update") && Array.isArray(body.r_failed)) {
    const failed = [...new Set(body.r_failed)];
    if (failed.length > 0 && failed.length <= R_PACKAGES.length && failed.every((p) => one(p, R_PACKAGES))) extra += `-f_${failed.join("+")}`;
  }
  if (kind === "stopped") {
    const missing = Array.isArray(body.missing) ? [...new Set(body.missing)] : [];
    if (missing.length === 0 || missing.length > CHECKS.length || !missing.every((m) => one(m, CHECKS))) return null;
    extra = `-${missing.join("+")}`;
  }
  if (kind !== "uninstall" && ENV.some((k) => body[k] !== undefined)) {
    const e = [body.agent, body.distro, body.herdr, body.r, body.python];
    const fine = one(e[0], AGENTS)
      && like(e[1], /^[a-z]{1,16}$/)
      && (one(e[2], ["none", "unknown"]) || like(e[2], /^\d{1,4}(\.\d{1,4}){1,2}$/))
      && (one(e[3], ["none", "unknown"]) || like(e[3], /^\d{1,2}\.\d{1,2}$/))
      && one(e[4], ["uv", "none"]);
    if (!fine) return null;
    extra += `-e_${e.join("_")}`;
  }
  return `installs/${day}/${country}-${system}-${kind}-${source}-${version}${extra}.json`;
}

// "unknown": an installation from before the count, on a disk that doesn't keep when a
// folder was made.
const AGES = ["week", "month", "quarter", "older", "unknown"];

// The Blob name for a weekly "in use" ping, or null when it isn't shaped like one.
// `days` may be left out (Corral didn't note the whole week before): "u" then.
export function activeName(body, country, day) {
  if (!body || typeof body !== "object" || Array.isArray(body) || body.kind !== "active") return null;
  const { system, version, age, days } = body;
  if (!one(system, ["linux", "wsl", "macos"]) || !like(version, VERSION) || !one(age, AGES)) return null;
  if (days !== undefined && !(Number.isInteger(days) && days >= 0 && days <= 7)) return null;
  return `active/${day}/${country}-${system}-${version}-${age}-${days === undefined ? "u" : days}.json`;
}

// The Monday (UTC) of the week a day (2026-12-09) is in, as Corral counts weeks.
export function weekOf(day) {
  const n = Date.parse(`${day}T00:00:00Z`) / 86400000;
  return new Date((n - ((n + 3) % 7)) * 86400000).toISOString().slice(0, 10);
}

// The "in use" pings by week: how many, and by system, country, version, age and days.
export function tallyActive(pathnames) {
  const weeks = {};
  for (const pathname of pathnames) {
    const [, day, name] = pathname.split("/");
    const [country, system, version, age, days] = name.replace(/\.json$/, "").split("-");
    const week = (weeks[weekOf(day)] ||= { total: 0, system: {}, country: {}, version: {}, age: {}, days: {} });
    week.total += 1;
    for (const [group, key] of [["system", system], ["country", country], ["version", version], ["age", age], ["days", days]]) {
      week[group][key] = (week[group][key] || 0) + 1;
    }
  }
  return weeks;
}
