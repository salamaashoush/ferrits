// A name without a slash is looked for along the `PATH` of the environment
// the child is given, not this process's. An entry with nothing there is
// passed over, and so is a file there that is not executable, which is what
// the failure names when it is all there is: `EACCES` rather than `ENOENT`.
import { spawn } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = realpathSync(mkdtempSync(join(tmpdir(), "path-lookup-")));
const plain = join(root, "plain");
const runs = join(root, "runs");
mkdirSync(plain);
mkdirSync(runs);
writeFileSync(join(plain, "greet"), "#!/bin/sh\necho not this one\n");
writeFileSync(join(runs, "greet"), "#!/bin/sh\necho hello from runs\n");
chmodSync(join(runs, "greet"), 0o755);

function run(path: string): Promise<void> {
  const shown = path.replaceAll(root, "<root>");
  return new Promise((done) => {
    const child = spawn("greet", [], { env: { PATH: path } });
    let out = "";
    child.stdout.on("data", (d: Buffer) => (out += d.toString()));
    child.on("error", (e) => console.log(shown, "error", (e as NodeJS.ErrnoException).code));
    child.on("close", (code) => {
      if (code !== null && code >= 0) console.log(shown, code, out.trim());
      done();
    });
  });
}

await run(`/nonexistent:${plain}:${runs}`);
await run(`/nonexistent:${plain}`);
await run("/nonexistent");
rmSync(root, { recursive: true });
