// A Chromium that draws on the GPU: Playwright's, through Mesa's D3D12 driver on WSL.
import { createRequire } from "node:module";
import { existsSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
const root = process.env.PLAYWRIGHT || new URL("../demo-video/node_modules/playwright-core", import.meta.url).pathname;
const { chromium } = createRequire(import.meta.url)(root);
export async function open() {
  const cache = homedir() + "/.cache/ms-playwright/";
  const exe = process.env.CHROMIUM || readdirSync(cache).filter((d) => /^chromium-\d+$/.test(d)).sort().map((d) => cache + d + "/chrome-linux64/chrome").find(existsSync);
  return chromium.launch({ executablePath: exe,
    args: ["--headless=new", "--use-angle=gl", "--ignore-gpu-blocklist", "--allow-file-access-from-files", "--disable-gpu-vsync"],
    env: { ...process.env, GALLIUM_DRIVER: "d3d12", MESA_D3D12_DEFAULT_ADAPTER_NAME: "NVIDIA", LD_LIBRARY_PATH: "/usr/lib/wsl/lib" } });
}
