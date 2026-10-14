// `spawn` started in a directory, with an environment of the program's own,
// and with each of the child's descriptors piped, inherited or ignored.
import { spawn } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function run(line: string, cwd: string, env: Record<string, string | undefined>): Promise<number> {
  const child = spawn("sh", ["-c", line], { cwd, env, stdio: "inherit" });
  return new Promise((resolve) => child.on("close", (code) => resolve(code ?? -1)));
}
function capture(line: string, cwd: string, env: Record<string, string | undefined>): Promise<string> {
  const child = spawn("sh", ["-c", line], { cwd, env, stdio: ["ignore", "pipe", "ignore"] });
  let text = "";
  child.stdout.on("data", (chunk: Buffer) => (text += chunk.toString()));
  return new Promise((resolve) => child.on("close", () => resolve(text.trim())));
}
const dir = realpathSync(mkdtempSync(join(tmpdir(), "spawn-")));
const env = { PATH: process.env.PATH, GREETING: "hello", GONE: undefined };
console.log(await run(`test "$PWD" = "${dir}" && echo "$GREETING from cwd"; exit 3`, dir, env));
const line = `test "$PWD" = "${dir}" && echo in-dir; ` + 'echo "${GREETING}-${GONE:-unset}"; echo hidden >&2';
console.log(await capture(line, dir, env));
console.log(await run("exit 0", dir, { PATH: process.env.PATH }));
rmSync(dir, { recursive: true });
