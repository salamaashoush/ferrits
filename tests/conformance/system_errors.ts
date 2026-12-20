// A failed call into the system is an `Error` carrying node's `errno`, `code`
// and `syscall`, and whichever of a path and a destination, an address and a
// port, or the arguments of a process that never started the call had. A
// program reads them through `NodeJS.ErrnoException`, or asks with `in`, and
// `fetch` carries the socket's error as the `cause` of its own. The failures
// raised inside a call print as node prints them without frames; the ones
// thrown where the program called print field by field, node's carrying the
// stack in front.
import { readFileSync, renameSync, readdirSync, readFile, promises } from "node:fs";
import * as fs from "node:fs";
import net from "node:net";
import { spawn } from "node:child_process";

function fields(e: unknown): void {
  const x = e as NodeJS.ErrnoException & { dest?: string; address?: string; port?: number; spawnargs?: string[] };
  console.log(x.message, x.errno, x.code, x.syscall, x.path, x.dest, x.address, x.port, x.spawnargs);
}

try { readFileSync("/nonexistent/file"); } catch (e) { fields(e); }
try { renameSync("/nonexistent/a", "/nonexistent/b"); } catch (e) { fields(e); }
try { readdirSync("/nonexistent/dir"); } catch (e) {
  if (e instanceof Error && "code" in e) console.log("in", e.code, "errno" in e, "dest" in e, "hostname" in e);
}
await new Promise<void>((done) => {
  readFile("/nonexistent/callback", (e) => {
    console.log(e);
    done();
  });
});
try { await promises.readFile("/nonexistent/promise"); } catch (e) { console.log(e); }
try { await fs.promises.stat("/nonexistent/stat"); } catch (e) { fields(e); }
const here = process.cwd();
try { process.chdir("/nonexistent/dir"); } catch (e) {
  const x = e as NodeJS.ErrnoException & { dest?: string };
  console.log(x.message === `ENOENT: no such file or directory, chdir '${here}' -> '/nonexistent/dir'`, x.syscall, x.path === here, x.dest);
}

// A port that was listened on and closed again, so nothing answers there.
const closed = await new Promise<number>((done) => {
  const server = net.createServer();
  server.listen(0, "127.0.0.1", () => {
    const port = (server.address() as net.AddressInfo).port;
    server.close(() => done(port));
  });
});
await new Promise<void>((done) => {
  const socket = net.connect(closed, "127.0.0.1");
  socket.on("error", (e) => {
    const x = e as NodeJS.ErrnoException & { address?: string; port?: number };
    console.log(x.message === `connect ECONNREFUSED 127.0.0.1:${closed}`, x.errno, x.code, x.syscall, x.address, x.port === closed);
    done();
  });
});
await new Promise<void>((done) => {
  const child = spawn("ferrits-no-such-program", ["a", "b"]);
  child.on("error", (e) => {
    fields(e);
    done();
  });
});

for (const url of [`http://127.0.0.1:${closed}/`, "http://127.0.0.1:9/"]) {
  try {
    await fetch(url);
  } catch (e) {
    const err = e as Error;
    const cause = err.cause;
    console.log(err.name, err.message, cause instanceof Error);
    if (cause instanceof Error) {
      console.log(cause.message.replace(String(closed), "<port>"), "code" in cause && cause.code, "syscall" in cause && cause.syscall);
    }
  }
}

const timer: NodeJS.Timeout = setTimeout(() => {}, 1);
clearTimeout(timer);
const env: NodeJS.ProcessEnv = process.env;
console.log(typeof env.PATH);
