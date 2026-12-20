import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const root = dirname(fileURLToPath(import.meta.url));
const { values } = parseArgs({ options: {
  "reference-only": { type: "boolean", default: false },
  sanitize: { type: "boolean", default: false },
  compiler: { type: "string", default: resolve(root, "../../../../target/release/ferrits") }
} });
const expected = JSON.parse(readFileSync(join(root, "expected.json"), "utf8"));
const logs = mkdtempSync(join(tmpdir(), "ferrits-effect-extended-"));
let failures = 0;
let nativePassed = 0;

function check(name, command, args, output, label) {
  const result = spawnSync(command, args, {
    encoding: "utf8", timeout: 1_500_000, maxBuffer: 64 * 1024 * 1024
  });
  const passed = !result.error && result.status === 0 && result.stdout === output && result.stderr === "";
  if (!passed) {
    const log = join(logs, `${name}.${label}.log`);
    writeFileSync(log, JSON.stringify({ command, args, status: result.status,
      signal: result.signal, error: result.error?.message, expected: output,
      stdout: result.stdout, stderr: result.stderr }, null, 2) + "\n");
    console.error(`FAIL ${label} ${name}: ${log}`);
    failures++;
  }
  return passed;
}

for (const [name, output] of Object.entries(expected)) {
  const source = join(root, name);
  if (!check(name, process.execPath, [source], output, "node")) continue;
  if (values["reference-only"]) {
    console.log(`PASS node ${name}`);
    continue;
  }
  const args = ["run", "--unchecked-index", "--rc-check"];
  if (values.sanitize) args.push("--sanitize");
  args.push(source);
  if (check(name, values.compiler, args, output, "native")) {
    nativePassed++;
    console.log(`PASS native ${name}`);
  }
}
if (!values["reference-only"]) console.log(`${nativePassed}/${Object.keys(expected).length} extended native programs passed`);
process.exitCode = failures ? 1 : 0;
