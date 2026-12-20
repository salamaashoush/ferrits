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
//
// The page is served from 127.0.0.1 rather than opened from a file, and so is
// every other `.ts` beside the program, stripped the same way. A worklet's
// module is fetched as a module script, which a `file://` page may not do,
// and the page's own URL is what `new URL("./processor.ts",
// import.meta.url)` resolves against.

import { stripTypeScriptTypes } from "node:module";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";

process.removeAllListeners("warning");
const program = process.argv[2];
const source = stripTypeScriptTypes(readFileSync(program, "utf8"));
const dir = mkdtempSync(join(tmpdir(), "ferrits-webaudio-"));
const page = `<!doctype html><script type=module>
window.__out = [];
const log = (...a) => { window.__out.push(a.map(String).join(" ")); };
console.log = log;
window.addEventListener("error", (e) => log("ERROR " + e.message));
window.addEventListener("unhandledrejection", (e) => log("REJECTION " + e.reason));
${source}
</script>`;
const server = createServer((req, res) => {
  const name = decodeURIComponent(new URL(req.url, "http://127.0.0.1").pathname.slice(1));
  if (name === "") {
    res.writeHead(200, { "content-type": "text/html" }).end(page);
    return;
  }
  const file = join(dirname(program), basename(name));
  let text;
  try {
    text = stripTypeScriptTypes(readFileSync(file, "utf8"));
  } catch {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "content-type": "text/javascript" }).end(text);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}/`;

// `--disable-field-trial-config` because Chrome for Testing otherwise applies
// Chromium's field trial testing configuration, which turns on features the
// release ships off: Chrome 154 decoded Vorbis with Symphonia under it and
// with FFmpeg without it. A page in Stable Chrome on a fresh profile has no
// variations seed yet, so the code's own defaults are what it runs.
const chrome = spawn(process.env.FERRITS_CHROME, ["--headless=new", "--no-sandbox", "--disable-gpu",
  "--disable-field-trial-config",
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
const target = targets.find((t) => t.type === "page");
const ws = new WebSocket(target.webSocketDebuggerUrl);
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
await call("Page.navigate", { url: origin });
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
// The profile is Chrome's until it has exited: removing it while the browser
// is still writing its last files fails with ENOTEMPTY and prints node's
// stack after the page's lines.
await new Promise((resolve) => {
  chrome.once("exit", resolve);
  chrome.kill();
});
server.close();
rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
process.exit(0);
