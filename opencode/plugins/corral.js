// Corral's hooks for opencode. `corral install` links it into opencode's plugins folder
// and `corral uninstall` takes it out.
//
// opencode has no hook that runs when a session starts, as Claude Code, Codex and Gemini
// CLI have. This plugin does the same from the system prompt: at a session's first
// request it asks `corral context --agent-start` what to tell the agent (nothing outside
// a herdr workspace with Corral's panes, or with `corral config agent_hint off`), and adds
// it to that session's system prompt from then on. After a compaction it asks again, as
// Claude Code's and Codex's start hooks run again then. If Corral isn't there or doesn't
// answer within 5 seconds, it adds nothing.
//
// Nor has it a hook at the end of a turn that can send the agent back to work, as the
// others' Stop and AfterAgent do. When a session goes idle, this plugin runs `corral
// _turn-review opencode` with what those hooks get (the session, its folder, the user's
// last words, and whether this turn was already sent back after a review); a subagent's
// session going idle isn't the end of a turn. When the
// review has concerns, it sends them to the session as a new message, which the agent
// answers; its line for the user shows as a toast. A turn reviewed once isn't again.
//
// opencode keeps no transcript a hook can read, as the others do: the plugin passes the
// turn's shell commands, file reads and file writes (its subagents' too) as tool_calls,
// for Corral to record what the agent ran, opened, wrote or deleted outside it.
//
// Before a shell command runs, it asks `corral _shell-check opencode`, as the others'
// PreToolUse and BeforeTool hooks do: when the command runs R or Python code that is high
// risk, the user decides in Corral's popup, and a refusal stops the command with why. If
// Corral isn't there or doesn't answer, the command runs.
import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

const corral = join(homedir(), ".local/bin/corral");

// What each session was told, asked once per session.
const told = new Map();
// The user's last words in each session, and the sessions sent back after a review.
const asked = new Map();
const sentBack = new Set();
// Subagents' sessions: one going idle isn't the end of the user's turn. Their calls are
// their parent's.
const children = new Set();
const parents = new Map();
// Each session's shell commands, file reads and writes since its last turn ended: up to 500 and
// 256 KB in all, so that what the hook gets (with the user's words, up to 8000
// characters) stays well under the 1 MB it reads. The rest are counted, in batches named
// after their first call, so that Corral counts each batch once even when it gets it
// twice.
const calls = new Map();
const sizes = new Map();
const dropped = new Map();
const MAX_CALLS = 500;
const MAX_BYTES = 256 * 1024;
const MAX_PROMPT = 8000;

// Counts a call left out of a session's turn.
function drop(id, call) {
  const batches = dropped.get(id) ?? [];
  const last = batches[batches.length - 1];
  if (last && !last.sent) last.n++;
  else batches.push({ id: `dropped:${id}:${call.id}`, n: 1, sent: false });
  dropped.set(id, batches);
}

// Adds calls to a session's turn, within the limits.
function keep(id, list) {
  const kept = calls.get(id) ?? [];
  let used = sizes.get(id) ?? 0;
  for (const call of list) {
    const size = Buffer.byteLength(JSON.stringify(call));
    if (kept.length < MAX_CALLS && used + size <= MAX_BYTES) {
      kept.push(call);
      used += size;
    } else {
      drop(id, call);
    }
  }
  calls.set(id, kept);
  sizes.set(id, used);
}

// The paragraph for the agent, or "" when there is none.
function hint() {
  return new Promise((resolve) => {
    execFile(corral, ["context", "--agent-start"], { timeout: 5000 }, (err, stdout) => {
      if (err) return resolve("");
      try {
        const text = JSON.parse(stdout)?.hookSpecificOutput?.additionalContext;
        resolve(typeof text === "string" ? text : "");
      } catch {
        resolve("");
      }
    });
  });
}

// The review of the turn that just ended, as the hooks answer: out is {decision, reason,
// systemMessage}, or null when there is nothing to say; ran says whether Corral ran to its
// end. A review takes up to 6 minutes.
function turnReview(input) {
  return new Promise((resolve) => {
    const child = execFile(corral, ["_turn-review", "opencode"], { timeout: 360000 }, (err, stdout) => {
      try {
        resolve({ out: stdout.trim() ? JSON.parse(stdout) : null, ran: !err });
      } catch {
        resolve({ out: null, ran: !err });
      }
    });
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify(input));
  });
}

// Corral's word on a shell command before it runs: the reason when it must not, or null.
// The popup can wait 5 minutes for the user.
function shellCheck(command, workdir, callID) {
  return new Promise((resolve) => {
    const child = execFile(corral, ["_shell-check", "opencode"], { timeout: 330000 }, (err, stdout) => {
      try {
        const out = stdout.trim() ? JSON.parse(stdout) : null;
        resolve(out?.decision === "deny" && typeof out.reason === "string" ? out.reason : null);
      } catch {
        resolve(null);
      }
    });
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify({ tool_name: "bash", tool_input: { command, workdir }, tool_use_id: callID, cwd: workdir }));
  });
}

export const CorralStartHook = async ({ client, directory }) => ({
  event: async ({ event }) => {
    const id = event?.properties?.sessionID ?? "";
    // After a compaction, the next request asks again: the consoles or agent_hint may have changed.
    if (event?.type === "session.compacted") told.delete(id);
    const info = event?.properties?.info;
    if ((event?.type === "session.created" || event?.type === "session.updated") && info?.parentID) {
      children.add(info.id);
      parents.set(info.id, info.parentID);
    }
    if (event?.type !== "session.idle" || !id || children.has(id)) return;
    const again = sentBack.delete(id);
    const turn = calls.get(id) ?? [];
    const lost = dropped.get(id) ?? [];
    calls.delete(id);
    sizes.delete(id);
    dropped.delete(id);
    const { out, ran } = await turnReview({
      hook_event_name: "session.idle",
      session_id: id,
      cwd: directory,
      // Corral reads 4000 characters of them; cut by characters, so that none is split.
      prompt: Array.from(asked.get(id) ?? "").slice(0, MAX_PROMPT).join(""),
      stop_hook_active: again,
      tool_calls: turn,
      tool_calls_dropped: lost.map(({ id, n }) => ({ id, n })),
    });
    // Corral didn't run to its end: the calls wait for the next turn's end, before the
    // ones made since (Corral records each call once).
    if (!ran) {
      const since = calls.get(id) ?? [];
      calls.delete(id);
      sizes.delete(id);
      dropped.set(id, [...lost.map((b) => ({ ...b, sent: true })), ...(dropped.get(id) ?? [])]);
      keep(id, [...turn, ...since]);
    }
    if (!out) return;
    if (out.decision === "block" && typeof out.reason === "string") {
      sentBack.add(id);
      try {
        await client.session.promptAsync({ path: { id }, body: { parts: [{ type: "text", text: out.reason }] } });
      } catch {
        sentBack.delete(id);
      }
    }
    if (typeof out.systemMessage === "string") {
      const variant = out.decision === "block" ? "warning" : "info";
      await client.tui.showToast({ body: { message: out.systemMessage, variant } }).catch(() => {});
    }
  },
  // The turn's shell commands, file reads and writes, as they start: only the fields Corral
  // reads (not what a write puts in the file), and the folder a command runs in.
  "tool.execute.before": async (input, output) => {
    const tool = input?.tool;
    if (!["bash", "read", "grep", "write", "edit"].includes(tool)) return;
    // A subagent's calls are its root session's turn, however deep it is.
    let id = input?.sessionID ?? "";
    for (let hops = 0; parents.has(id) && hops < 50; hops++) id = parents.get(id);
    const args = {};
    for (const k of ["command", "workdir", "filePath", "path", "include"]) {
      if (typeof output?.args?.[k] === "string") args[k] = output.args[k];
    }
    // A command the user refused doesn't run: not one of the turn's.
    if (tool === "bash" && typeof args.command === "string") {
      const refused = await shellCheck(args.command, args.workdir ?? directory, String(input?.callID ?? ""));
      if (refused) throw new Error(refused);
    }
    keep(id, [{ id: String(input?.callID ?? ""), tool, args }]);
  },
  // The user's words, for the review's brief: not Corral's own message after a review. A
  // message with none (a file alone) leaves none, not the last message's.
  "chat.message": async (input, output) => {
    const text = (output?.parts ?? []).filter((p) => p?.type === "text" && !p.synthetic).map((p) => p.text).join("\n").trim();
    if (!text.startsWith("[corral]")) asked.set(input?.sessionID ?? "", text);
  },
  "experimental.chat.system.transform": async (input, output) => {
    const id = input?.sessionID ?? "";
    if (!told.has(id)) told.set(id, hint());
    const text = await told.get(id);
    if (text && Array.isArray(output?.system)) output.system.push(text);
  },
});
