// The opencode plugin (plugins/corral.js) with a stand-in for `corral`: node --test opencode/corral.test.js
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, chmodSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const home = mkdtempSync(join(tmpdir(), "corral-opencode-"));
mkdirSync(join(home, ".local/bin"), { recursive: true });
const corral = join(home, ".local/bin/corral");
const calls = join(home, "calls");
// What the stand-in answers: `say` holds the JSON, or "fail" to exit with an error.
const say = join(home, "say");
writeFileSync(corral, `#!/bin/sh\necho "$*" >> '${calls}'\nwhat=$(cat '${say}')\n[ "$what" = fail ] && exit 1\nprintf '%s' "$what"\n`);
chmodSync(corral, 0o755);
process.env.HOME = home;
const { CorralStartHook } = await import("./plugins/corral.js");
const hooks = await CorralStartHook({});
const transform = hooks["experimental.chat.system.transform"];

async function system(sessionID) {
  const output = { system: ["opencode's own"] };
  await transform({ sessionID }, output);
  return output.system;
}

const told = (text) => JSON.stringify({ hookSpecificOutput: { hookEventName: "SessionStart", additionalContext: text } });
const asked = () => readFileSync(calls, "utf8").trim().split("\n");

test("adds what Corral says to the system prompt, asking once per session", async () => {
  writeFileSync(say, told("Corral is open in this herdr workspace."));
  assert.deepEqual(await system("s1"), ["opencode's own", "Corral is open in this herdr workspace."]);
  writeFileSync(say, told("something else"));
  assert.deepEqual(await system("s1"), ["opencode's own", "Corral is open in this herdr workspace."]);
  assert.deepEqual(asked(), ["context --agent-start"]);
  assert.deepEqual(await system("s2"), ["opencode's own", "something else"]);
});

test("asks again after the session is compacted", async () => {
  writeFileSync(say, told("before"));
  assert.deepEqual(await system("c1"), ["opencode's own", "before"]);
  writeFileSync(say, "");
  assert.deepEqual(await system("c1"), ["opencode's own", "before"]);
  await hooks.event({ event: { type: "session.compacted", properties: { sessionID: "c1" } } });
  assert.deepEqual(await system("c1"), ["opencode's own"], "agent_hint off, or Corral closed, after the compaction");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "c1" } } });
});

test("adds nothing when Corral says nothing, fails or answers something else", async () => {
  for (const [sessionID, answer] of [["quiet", ""], ["failed", "fail"], ["other", "not json"], ["shape", '{"hookSpecificOutput":{}}']]) {
    writeFileSync(say, answer);
    assert.deepEqual(await system(sessionID), ["opencode's own"], answer);
  }
});
