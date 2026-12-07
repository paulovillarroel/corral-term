// Tests for the names api/installed.js stores pings under: node --test api/_names.test.js
// (the Tests workflow runs it). They need nothing installed.
import test from "node:test";
import assert from "node:assert/strict";
import { activeName, pingName, tallyActive, weekOf } from "./_names.js";

// What `corral _usage-count` sends (rs/src/install.rs, the_weekly_ping_says_only_this).
const weekly = { kind: "active", version: "0.3.14", system: "wsl", age: "month", days: 3 };

test("a weekly ping is stored under active/, apart from the installs", () => {
  assert.equal(activeName(weekly, "CL", "2026-12-08"), "active/2026-12-08/CL-wsl-0.3.14-month-3.json");
  const { days, ...unknown } = weekly;
  assert.equal(activeName(unknown, "BR", "2026-12-08"), "active/2026-12-08/BR-wsl-0.3.14-month-u.json");
  assert.equal(activeName({ ...weekly, days: 0, age: "older", system: "macos" }, "CL", "2026-12-08"),
    "active/2026-12-08/CL-macos-0.3.14-older-0.json");
  assert.equal(activeName({ ...weekly, age: "unknown" }, "CL", "2026-12-08"), "active/2026-12-08/CL-wsl-0.3.14-unknown-3.json");
});

test("a weekly ping with anything off its lists is turned away", () => {
  for (const off of [
    { kind: "new" }, { system: "other" }, { system: "windows" }, { version: "0.3" }, { version: "0.3.14-x" },
    { age: "year" }, { age: undefined }, { days: 8 }, { days: -1 }, { days: 2.5 }, { days: "3" }, { days: null },
  ]) {
    assert.equal(activeName({ ...weekly, ...off }, "CL", "2026-12-08"), null, JSON.stringify(off));
  }
  for (const body of [null, "active", [weekly], 3]) assert.equal(activeName(body, "CL", "2026-12-08"), null);
  // Fields it doesn't know are ignored, so a newer Corral still counts.
  assert.ok(activeName({ ...weekly, more: "x" }, "CL", "2026-12-08"));
});

test("an install ping never passes for a weekly one, nor the other way", () => {
  assert.equal(pingName(weekly, "CL", "2026-12-08"), null);
  const install = { kind: "new", system: "wsl", source: "release", version: "0.3.14" };
  assert.equal(pingName(install, "CL", "2026-12-08"), "installs/2026-12-08/CL-wsl-new-release-0.3.14.json");
  assert.equal(activeName(install, "CL", "2026-12-08"), null);
});

test("weeks start on Monday, in UTC, as Corral counts them", () => {
  assert.equal(weekOf("2026-12-07"), "2026-12-07");
  assert.equal(weekOf("2026-12-13"), "2026-12-07");
  assert.equal(weekOf("2026-12-14"), "2026-12-14");
  assert.equal(weekOf("2026-12-06"), "2026-11-30");
  assert.equal(weekOf("2027-01-01"), "2026-12-28");
});

test("the weekly pings are counted by week", () => {
  const weeks = tallyActive([
    "active/2026-12-08/CL-wsl-0.3.14-month-3-AbC123.json",
    "active/2026-12-10/BR-macos-0.3.14-week-u-XyZ789.json",
    "active/2026-12-14/CL-wsl-0.3.14-month-5-QwE456.json",
  ]);
  assert.deepEqual(Object.keys(weeks), ["2026-12-07", "2026-12-14"]);
  assert.equal(weeks["2026-12-07"].total, 2);
  assert.deepEqual(weeks["2026-12-07"].system, { wsl: 1, macos: 1 });
  assert.deepEqual(weeks["2026-12-07"].days, { 3: 1, u: 1 });
  assert.deepEqual(weeks["2026-12-14"].age, { month: 1 });
});
