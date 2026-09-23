// A Web Audio program in headless Chrome, with the page's own implementation:
// the reference the `audio` group holds the engine to, since node has none.
//
//   node chrome.mjs FILE.ts
//
// The types are stripped with node's own `stripTypeScriptTypes`, the result
// runs as a module in a page, and what it logged is printed once a line ends
// in ": ok", an error or rejection is reported, or a minute passes. The page
// is driven over the DevTools protocol rather than with `--dump-dom`, whose
// virtual clock runs ahead of an offline render and returns before it ends.

import { stripTypeScriptTypes } from "node:module";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";

process.removeAllListeners("warning");
const source = stripTypeScriptTypes(readFileSync(process.argv[2], "utf8"));
const dir = mkdtempSync(join(tmpdir(), "tsllvm-webaudio-"));
writeFileSync(join(dir, "page.html"), `<!doctype html><script type=module>
window.__out = [];
const log = (...a) => { window.__out.push(a.map(String).join(" ")); };
console.log = log;
window.addEventListener("error", (e) => log("ERROR " + e.message));
window.addEventListener("unhandledrejection", (e) => log("REJECTION " + e.reason));
${source}
</script>`);

const chrome = spawn(process.env.TSLLVM_CHROME, ["--headless=new", "--no-sandbox", "--disable-gpu",
  "--remote-debugging-port=0", "--autoplay-policy=no-user-gesture-required",
  "--user-data-dir=" + join(dir, "profile"), "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
const url = await new Promise((resolve) => {
  let text = "";
  chrome.stderr.on("data", (d) => {
    text += d;
    const m = text.match(/ws:\/\/\S+/);
    if (m) resolve(m[0]);
  });
});
const port = new URL(url).port;
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const pending = new Map();
ws.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message.result);
    pending.delete(message.id);
  }
});
const call = (method, params = {}) => new Promise((resolve) => {
  const n = ++id;
  pending.set(n, resolve);
  ws.send(JSON.stringify({ id: n, method, params }));
});
await call("Page.enable");
await call("Page.navigate", { url: "file://" + join(dir, "page.html") });
const deadline = Date.now() + 60000;
let lines = [];
while (Date.now() < deadline) {
  await new Promise((r) => setTimeout(r, 50));
  const res = await call("Runtime.evaluate", { expression: "JSON.stringify(window.__out || [])", returnByValue: true });
  lines = JSON.parse(res?.result?.value ?? "[]");
  if (lines.some((l) => /: ok$/.test(l) || /^(ERROR|REJECTION) /.test(l))) break;
}
process.stdout.write(lines.map((l) => l + "\n").join(""));
ws.close();
chrome.kill();
rmSync(dir, { recursive: true, force: true });
process.exit(0);
