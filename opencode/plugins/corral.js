// Corral's start hook for opencode. `corral install` links it into opencode's plugins
// folder and `corral uninstall` takes it out.
//
// opencode has no hook that runs when a session starts, as Claude Code, Codex and Gemini
// CLI have. This plugin does the same from the system prompt: at a session's first
// request it asks `corral context --agent-start` what to tell the agent (nothing outside
// a herdr workspace with Corral's panes, or with `corral config agent_hint off`), and adds
// it to that session's system prompt from then on, compactions included. It runs
// nothing else, and if Corral isn't there or doesn't answer within 5 seconds, it adds
// nothing.
import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

// What each session was told, asked once per session.
const told = new Map();

// The paragraph for the agent, or "" when there is none.
function hint() {
  return new Promise((resolve) => {
    const corral = join(homedir(), ".local/bin/corral");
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

export const CorralStartHook = async () => ({
  "experimental.chat.system.transform": async (input, output) => {
    const id = input?.sessionID ?? "";
    if (!told.has(id)) told.set(id, hint());
    const text = await told.get(id);
    if (text && Array.isArray(output?.system)) output.system.push(text);
  },
});
