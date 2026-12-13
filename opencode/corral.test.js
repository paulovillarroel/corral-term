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
// What the turn review was given on stdin.
const given = join(home, "given");
writeFileSync(corral, `#!/bin/sh\necho "$*" >> '${calls}'\n[ "$1" = _turn-review ] && cat > '${given}'\nwhat=$(cat '${say}')\n[ "$what" = fail ] && exit 1\nprintf '%s' "$what"\n`);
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

test("passes the turn's shell commands, file reads and writes, a subagent's too, to the turn review once", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  const before = hooks["tool.execute.before"];
  await hooks.event({ event: { type: "session.created", properties: { info: { id: "child", parentID: "t1" } } } });
  await before({ tool: "bash", sessionID: "t1", callID: "c1" }, { args: { command: "head data/a.csv", description: "peek", workdir: "/p/sub" } });
  await before({ tool: "edit", sessionID: "t1", callID: "c2" }, { args: { filePath: "a.R", oldString: "x", newString: "y" } });
  await before({ tool: "read", sessionID: "child", callID: "c3" }, { args: { filePath: "/p/data/a.parquet" } });
  await before({ tool: "write", sessionID: "t1", callID: "c4" }, { args: { filePath: "data/b.csv", content: "id,age\n1,40\n" } });
  await before({ tool: "glob", sessionID: "t1", callID: "c5" }, { args: { pattern: "*.csv" } });
  writeFileSync(say, "");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "t1" } } });
  const input = JSON.parse(readFileSync(given, "utf8"));
  // What a write or an edit puts in the file stays out.
  assert.deepEqual(input.tool_calls, [
    { id: "c1", tool: "bash", args: { command: "head data/a.csv", workdir: "/p/sub" } },
    { id: "c2", tool: "edit", args: { filePath: "a.R" } },
    { id: "c3", tool: "read", args: { filePath: "/p/data/a.parquet" } },
    { id: "c4", tool: "write", args: { filePath: "data/b.csv" } },
  ]);
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "t1" } } });
  assert.deepEqual(JSON.parse(readFileSync(given, "utf8")).tool_calls, []);
});

test("a deeper subagent's calls are its root session's, and the turn's size is bounded", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  const before = hooks["tool.execute.before"];
  await hooks.event({ event: { type: "session.created", properties: { info: { id: "kid", parentID: "root" } } } });
  await hooks.event({ event: { type: "session.created", properties: { info: { id: "grandkid", parentID: "kid" } } } });
  await before({ tool: "bash", sessionID: "grandkid", callID: "g1" }, { args: { command: "head data/a.csv" } });
  const long = "x".repeat(100 * 1024);
  for (const n of [1, 2, 3]) await before({ tool: "bash", sessionID: "root", callID: `big${n}` }, { args: { command: long } });
  writeFileSync(say, "");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "root" } } });
  const input = JSON.parse(readFileSync(given, "utf8"));
  assert.deepEqual(input.tool_calls.map((c) => c.id), ["g1", "big1", "big2"]);
  assert.deepEqual(input.tool_calls_dropped, [{ id: "dropped:root:big3", n: 1 }]);
});

test("when Corral doesn't run, the turn's calls wait for the next turn's end", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  const before = hooks["tool.execute.before"];
  await before({ tool: "bash", sessionID: "r1", callID: "a1" }, { args: { command: "head data/a.csv" } });
  writeFileSync(say, "fail");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "r1" } } });
  await before({ tool: "read", sessionID: "r1", callID: "a2" }, { args: { filePath: "data/b.csv" } });
  writeFileSync(say, "");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "r1" } } });
  assert.deepEqual(JSON.parse(readFileSync(given, "utf8")).tool_calls.map((c) => c.id), ["a1", "a2"]);
});

test("a batch of calls left out keeps its name when it is passed again, and a later one gets its own", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  const before = hooks["tool.execute.before"];
  const long = "x".repeat(200 * 1024);
  for (const n of [1, 2]) await before({ tool: "bash", sessionID: "d1", callID: `c${n}` }, { args: { command: long } });
  writeFileSync(say, "fail");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "d1" } } });
  assert.deepEqual(JSON.parse(readFileSync(given, "utf8")).tool_calls_dropped, [{ id: "dropped:d1:c2", n: 1 }]);
  await before({ tool: "bash", sessionID: "d1", callID: "c3" }, { args: { command: long } });
  writeFileSync(say, "");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "d1" } } });
  const input = JSON.parse(readFileSync(given, "utf8"));
  assert.deepEqual(input.tool_calls.map((c) => c.id), ["c1"]);
  assert.deepEqual(input.tool_calls_dropped, [{ id: "dropped:d1:c2", n: 1 }, { id: "dropped:d1:c3", n: 1 }]);
});

test("a message with no words of the user's leaves none, not the last message's; Corral's own leaves theirs", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  const idle = async () => {
    writeFileSync(say, "");
    await hooks.event({ event: { type: "session.idle", properties: { sessionID: "m1" } } });
    return JSON.parse(readFileSync(given, "utf8")).prompt;
  };
  await hooks["chat.message"]({ sessionID: "m1" }, { parts: [{ type: "text", text: "Mean age by region" }] });
  assert.equal(await idle(), "Mean age by region");
  await hooks["chat.message"]({ sessionID: "m1" }, { parts: [{ type: "file", url: "file:///p/plot.png" }, { type: "text", text: "Called the Read tool", synthetic: true }] });
  assert.equal(await idle(), "");
  await hooks["chat.message"]({ sessionID: "m1" }, { parts: [{ type: "text", text: "Share of adults" }] });
  await hooks["chat.message"]({ sessionID: "m1" }, { parts: [{ type: "text", text: "[corral] Corral reviewed this turn" }] });
  assert.equal(await idle(), "Share of adults");
});

test("the user's long words are cut, by characters, so that the turn's calls still reach Corral", async () => {
  const hooks = await CorralStartHook({ directory: "/p", client: { tui: { showToast: async () => {} } } });
  await hooks["chat.message"]({ sessionID: "w1" }, { parts: [{ type: "text", text: "é😀".repeat(450 * 1024) }] });
  await hooks["tool.execute.before"]({ tool: "read", sessionID: "w1", callID: "r1" }, { args: { filePath: "data/a.csv" } });
  writeFileSync(say, "");
  await hooks.event({ event: { type: "session.idle", properties: { sessionID: "w1" } } });
  const input = JSON.parse(readFileSync(given, "utf8"));
  assert.equal(Array.from(input.prompt).length, 8000);
  assert.ok(input.prompt.endsWith("😀"));
  assert.deepEqual(input.tool_calls.map((c) => c.id), ["r1"]);
});
