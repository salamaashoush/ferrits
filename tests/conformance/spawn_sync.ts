// `spawnSync` answers the whole run as a record: the status or the signal,
// both outputs under an encoding or as bytes, `null` for a descriptor that
// was not piped, and an `error` key only where the child never started.
// Reading through an output that is not there throws node's `TypeError`,
// which `tsc` accepts because it types both outputs as present.
import { spawnSync } from "node:child_process";

const ok = spawnSync("sh", ["-c", "echo hi; echo err >&2; exit 3"], { encoding: "utf8" });
console.log(ok.status, ok.signal, JSON.stringify(ok.stdout), JSON.stringify(ok.stderr), ok.pid > 0);
console.log(Object.keys(ok), ok.output);
console.log(ok.error === undefined);

const piped = spawnSync("echo", ["x"], { encoding: "utf8", stdio: ["inherit", "pipe", "pipe"] });
if (piped.status === 0) console.log("trim", piped.stdout.trim());

const inherited = spawnSync("echo", ["shown"], { stdio: "inherit" });
console.log(inherited.stdout, inherited.output);

const bytes = spawnSync("printf", ["ab"]);
console.log(bytes.stdout, bytes.status);

const fed = spawnSync("cat", [], { input: "fed in", encoding: "utf8" });
console.log(fed.stdout);

const killed = spawnSync("sh", ["-c", "kill -9 $$"], { encoding: "utf8" });
console.log(killed.status, killed.signal);

const missing = spawnSync("ferrits-no-such-command", ["a"], { encoding: "utf8" });
console.log(Object.keys(missing), missing.status, missing.pid, missing.stdout, missing.output);
console.log(missing.error instanceof Error, missing.error?.message);

const quiet = spawnSync("echo", ["x"], { stdio: "ignore", encoding: "utf8" });
try {
  console.log(quiet.stdout.trim());
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
try {
  console.log(quiet.stderr.length);
} catch (e) {
  console.log((e as Error).message);
}
try {
  console.log(missing.stdout[0]);
} catch (e) {
  console.log((e as Error).message);
}
