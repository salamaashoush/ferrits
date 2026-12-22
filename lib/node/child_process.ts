// `node:child_process`: node's `lib/child_process.js` and
// `internal/child_process.js` over `ferrits:internal/process_wrap`, as node's
// are over `internalBinding("process_wrap")`. The synchronous half is the
// table's under `ferrits:internal/child_process`, and every name this file does
// not declare is answered there.
//
// A child's piped descriptors are `Socket`s over `stream_wrap` handles, as
// node's are `net.Socket`s over `Pipe`s, so its output is a `Readable` that
// is read where the poller says it can be and its input a `Writable` that
// writes on the spot.

import * as wrap from "ferrits:internal/process_wrap";
import * as uv from "ferrits:internal/uv";
import { EventEmitter } from "./events.ts";
import { Socket } from "./net.ts";
import { AbortError, NodeError, NodeRangeError, NodeTypeError, invalidArgType, invalidArgValue, outOfRange } from "./internal/errors.ts";

export * from "ferrits:internal/child_process";

type Handle = ReturnType<typeof wrap.open>;

export type IOType = "overlapped" | "pipe" | "ignore" | "inherit";
export type StdioOptions = IOType | Array<IOType | "ipc" | number | null | undefined>;

export interface ProcessEnvOptions {
  uid?: number | undefined;
  gid?: number | undefined;
  cwd?: string | undefined;
  env?: Record<string, string | undefined> | undefined;
}

export interface CommonOptions extends ProcessEnvOptions {
  windowsHide?: boolean | undefined;
  timeout?: number | undefined;
}

export interface SpawnOptions extends CommonOptions {
  argv0?: string | undefined;
  stdio?: StdioOptions | undefined;
  detached?: boolean | undefined;
  shell?: boolean | string | undefined;
  windowsVerbatimArguments?: boolean | undefined;
  signal?: AbortSignal | undefined;
  killSignal?: NodeJS.Signals | number | undefined;
  serialization?: "json" | "advanced" | undefined;
}

export interface ChildProcessSpawnOptions {
  file: string;
  args?: readonly string[] | undefined;
  cwd?: string | undefined;
  envPairs?: string[] | undefined;
  stdio?: StdioOptions | undefined;
  detached?: boolean | undefined;
  uid?: number | undefined;
  gid?: number | undefined;
  windowsHide?: boolean | undefined;
  windowsVerbatimArguments?: boolean | undefined;
  serialization?: "json" | "advanced" | undefined;
}

export interface ForkOptions extends ProcessEnvOptions {
  execPath?: string | undefined;
  execArgv?: string[] | undefined;
  silent?: boolean | undefined;
  stdio?: StdioOptions | undefined;
  detached?: boolean | undefined;
  windowsVerbatimArguments?: boolean | undefined;
  signal?: AbortSignal | undefined;
  timeout?: number | undefined;
  killSignal?: NodeJS.Signals | number | undefined;
  serialization?: "json" | "advanced" | undefined;
}

export interface ExecOptions extends CommonOptions {
  shell?: string | undefined;
  signal?: AbortSignal | undefined;
  maxBuffer?: number | undefined;
  killSignal?: NodeJS.Signals | number | undefined;
  encoding?: BufferEncoding | "buffer" | null | undefined;
}

export interface ExecFileOptions extends CommonOptions {
  maxBuffer?: number | undefined;
  killSignal?: NodeJS.Signals | number | undefined;
  windowsVerbatimArguments?: boolean | undefined;
  shell?: boolean | string | undefined;
  signal?: AbortSignal | undefined;
  encoding?: BufferEncoding | "buffer" | null | undefined;
}

// What `exec` and `execFile` hand their callback where the command failed:
// node's generic error with the command line, the code, and whether and how
// it was killed on it.
export class ExecException extends Error {
  errno: number | undefined = undefined;
  syscall: string | undefined = undefined;
  path: string | undefined = undefined;
  spawnargs: string[] | undefined = undefined;
  cmd: string | undefined = undefined;
  killed: boolean | undefined = undefined;
  code: number | string | undefined = undefined;
  signal: string | null | undefined = undefined;
}

// A signal's name is a `string` here, which is how `NodeJS.Signals` is held:
// the check stage's own type for it is the literal set, and an argument read
// at one into `emit`'s inferred tuple has to be the type the field is held at.
interface ChildProcessEventMap {
  close: [code: number | null, signal: string | null];
  disconnect: [];
  error: [err: Error];
  exit: [code: number | null, signal: string | null];
  message: [message: unknown, sendHandle: unknown];
  spawn: [];
}

// What `getValidStdio` makes of one of `stdio`'s entries, in the form the
// handle reads: -1 for a pipe, -2 for nowhere, or a descriptor of this
// process's own.
const PIPE = -1;
const IGNORE = -2;

interface ValidatedStdio {
  stdio: number[];
  ipcFd: number;
}

function validStdio(stdio: StdioOptions): ValidatedStdio {
  const given: Array<IOType | "ipc" | number | null | undefined> =
    typeof stdio === "string" ? [stdio, stdio, stdio] : stdio.slice();
  while (given.length < 3) given.push(undefined);
  const out: number[] = [];
  let ipcFd = -1;
  for (let i = 0; i < given.length; i++) {
    const s = given[i] ?? (i < 3 ? "pipe" : "ignore");
    if (s === "ignore") out.push(IGNORE);
    else if (s === "pipe" || s === "overlapped" || (typeof s === "number" && s < 0)) out.push(PIPE);
    else if (s === "inherit") out.push(i);
    else if (typeof s === "number") out.push(s);
    else if (s === "ipc") {
      if (ipcFd !== -1) {
        throw new NodeError("ERR_IPC_ONE_PIPE", "Child process can have only one IPC pipe");
      }
      ipcFd = i;
      out.push(PIPE);
    } else throw invalidArgValue("stdio", s);
  }
  return { stdio: out, ipcFd };
}

interface Normalized {
  file: string;
  args: string[];
  cwd: string;
  envPairs: string[];
  hasEnv: boolean;
  detached: boolean;
}

function normalizeSpawnArguments(file: string, args: readonly string[] | undefined, options: SpawnOptions): Normalized {
  if (typeof file !== "string") throw invalidArgType("file", "string", file);
  if (file.length === 0) throw invalidArgValue("file", file, "cannot be empty");
  let list = args === undefined ? [] : args.slice();
  if (options.uid != null || options.gid != null) {
    throw new NodeError(
      "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM",
      "`spawn`'s `uid` and `gid` are a set of credentials, which `posix_spawn` cannot set, and are not built",
    );
  }
  let target = file;
  if (options.shell) {
    const command = list.length > 0 ? `${file} ${list.join(" ")}` : file;
    target = typeof options.shell === "string" ? options.shell : "/bin/sh";
    list = ["-c", command];
  }
  list.unshift(typeof options.argv0 === "string" ? options.argv0 : target);
  const envPairs: string[] = [];
  const env = options.env;
  if (env) {
    for (const key in env) {
      const value = env[key];
      if (value !== undefined) envPairs.push(`${key}=${value}`);
    }
  }
  return {
    file: target,
    args: list,
    cwd: options.cwd ?? "",
    envPairs,
    hasEnv: env ? true : false,
    detached: !!options.detached,
  };
}

function unpiped(name: string): NodeTypeError {
  return new NodeTypeError(
    "ERR_INVALID_STATE",
    `this child's ${name} is not piped, its \`stdio\` option having sent it elsewhere, and node's null for it is not built`,
  );
}

export class ChildProcess extends EventEmitter<ChildProcessEventMap> {
  _closesNeeded = 1;
  _closesGot = 0;
  connected = false;
  channel: Socket | null = null;
  signalCode: string | null = null;
  exitCode: number | null = null;
  killed = false;
  spawnfile = "";
  spawnargs: string[] = [];
  pid: number | undefined = undefined;
  stdio: (Socket | null)[] = [];
  #handle: Handle | null;
  #stdin: Socket | null = null;
  #stdout: Socket | null = null;
  #stderr: Socket | null = null;
  #ipcBuf = "";

  constructor() {
    super();
    this.#handle = wrap.open((exitCode, signalCode) => this.#onexit(exitCode, signalCode));
  }

  get _handle(): Handle | null {
    return this.#handle;
  }

  // node's `@types` has these nullable, a child's descriptor sent elsewhere
  // by `stdio` being null; here each is the stream, and asking for one that
  // is not piped stops by name.
  get stdin(): Socket {
    const s = this.#stdin;
    if (!s) throw unpiped("stdin");
    return s;
  }

  get stdout(): Socket {
    const s = this.#stdout;
    if (!s) throw unpiped("stdout");
    return s;
  }

  get stderr(): Socket {
    const s = this.#stderr;
    if (!s) throw unpiped("stderr");
    return s;
  }

  #onexit(exitCode: number, signalCode: string): void {
    if (signalCode !== "") this.signalCode = signalCode;
    else this.exitCode = exitCode;
    if (this.#stdin) this.#stdin.destroy();
    const handle = this.#handle;
    if (handle) {
      handle.close();
      this.#handle = null;
    }
    if (exitCode < 0) this.emit("error", uv.spawnException(exitCode, this.spawnfile, this.spawnargs.slice(1)));
    else this.emit("exit", this.exitCode, this.signalCode);
    // Whatever nobody has read is pulled through, so it reaches its end and
    // the child its `close`; a turn later, which is a program's last chance
    // to start reading what the child wrote once it has gone.
    process.nextTick(() => this.#flushStdio());
    maybeClose(this);
  }

  #flushStdio(): void {
    for (const stream of this.stdio) {
      if (!stream || !stream.readable) continue;
      stream.resume();
    }
  }

  #spawn(n: Normalized, stdio: number[], ipcFd: number): number {
    this.spawnfile = n.file;
    this.spawnargs = n.args;
    const handle = this.#handle!;
    const err = handle.spawn(n.file, n.args, n.cwd, n.envPairs, n.hasEnv, stdio, n.detached);
    if (err !== 0) {
      const name = uv.errname(err);
      if (name === "EACCES" || name === "EAGAIN" || name === "EMFILE" || name === "ENFILE" || name === "ENOENT") {
        process.nextTick(() => this.#onexit(err, ""));
        if (name === "EMFILE" || name === "ENFILE") return err;
      } else {
        handle.close();
        this.#handle = null;
        throw uv.errnoException(err, "spawn");
      }
    } else {
      process.nextTick(() => this.emit("spawn"));
    }
    this.pid = err === 0 ? handle.pid : undefined;
    this.stdio = [];
    for (let i = 0; i < stdio.length; i++) {
      if (stdio[i] !== PIPE) {
        this.stdio.push(null);
        continue;
      }
      if (i === ipcFd) {
        if (err === 0) {
          const ipcSocket = new Socket({ readable: true, writable: true }, handle.stdio(i));
          this.channel = ipcSocket;
          this.connected = true;
          this._closesNeeded++;
          ipcSocket.on("data", (chunk: string | Buffer) => {
            this.#ipcBuf += typeof chunk === "string" ? chunk : chunk.toString("utf8");
            let nl = this.#ipcBuf.indexOf("\n");
            while (nl !== -1) {
              const line = this.#ipcBuf.slice(0, nl);
              this.#ipcBuf = this.#ipcBuf.slice(nl + 1);
              if (line.length > 0) {
                try {
                  this.emit("message", JSON.parse(line), undefined);
                } catch (e) {
                  this.emit("error", e as Error);
                }
              }
              nl = this.#ipcBuf.indexOf("\n");
            }
          });
          ipcSocket.on("close", () => {
            if (this.connected) {
              this.connected = false;
              this.emit("disconnect");
            }
            maybeClose(this);
          });
        }
        this.stdio.push(null);
        continue;
      }
      const socket = new Socket({ readable: i > 0 }, err === 0 ? handle.stdio(i) : undefined);
      if (i > 0 && err === 0) {
        this._closesNeeded++;
        socket.on("close", () => maybeClose(this));
      }
      this.stdio.push(socket);
    }
    this.#stdin = this.stdio.length >= 1 ? this.stdio[0] : null;
    this.#stdout = this.stdio.length >= 2 ? this.stdio[1] : null;
    this.#stderr = this.stdio.length >= 3 ? this.stdio[2] : null;
    return err;
  }

  spawn(options: ChildProcessSpawnOptions): number {
    if (options === null || typeof options !== "object") {
      throw invalidArgType("options", "object", options);
    }
    if (typeof options.file !== "string") {
      throw invalidArgType("options.file", "string", options.file);
    }
    if (options.uid != null || options.gid != null) {
      throw new NodeError(
        "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM",
        "`spawn`'s `uid` and `gid` are a set of credentials, which `posix_spawn` cannot set, and are not built",
      );
    }
    if (options.serialization !== undefined && options.serialization !== "json" && options.serialization !== "advanced") {
      throw invalidArgValue("options.serialization", options.serialization);
    }
    const serialization = options.serialization ?? "json";
    const { stdio, ipcFd } = validStdio(options.stdio ?? "pipe");
    const spawnargs = options.args === undefined ? [options.file] : options.args.slice();
    if (spawnargs.length === 0) spawnargs.push(options.file);
    let envPairs: string[];
    let hasEnv: boolean;
    if (options.envPairs !== undefined) {
      envPairs = options.envPairs.slice();
      hasEnv = true;
    } else if (ipcFd !== -1) {
      envPairs = [];
      for (const key in process.env) {
        const val = process.env[key];
        if (val !== undefined) envPairs.push(`${key}=${val}`);
      }
      hasEnv = true;
    } else {
      envPairs = [];
      hasEnv = false;
    }
    if (ipcFd !== -1) {
      envPairs.push(`NODE_CHANNEL_FD=${ipcFd}`);
      envPairs.push(`NODE_CHANNEL_SERIALIZATION_MODE=${serialization}`);
    }
    const n: Normalized = {
      file: options.file,
      args: spawnargs,
      cwd: options.cwd ?? "",
      envPairs,
      hasEnv,
      detached: !!options.detached,
    };
    const err = this.#spawn(n, stdio, ipcFd);
    if (options.args === undefined) {
      this.spawnargs = [];
    }
    return err;
  }

  _spawnNormalized(n: Normalized, stdio: number[], ipcFd = -1): number {
    return this.#spawn(n, stdio, ipcFd);
  }

  send(message: unknown, callback?: (error: Error | null) => void): boolean {
    if (!this.connected || !this.channel) {
      const err = new NodeError("ERR_IPC_CHANNEL_CLOSED", "Channel closed");
      if (typeof callback === "function") {
        process.nextTick(() => callback(err));
      } else {
        this.emit("error", err);
      }
      return false;
    }
    const payload = JSON.stringify(message) + "\n";
    if (typeof callback === "function") {
      return this.channel.write(payload, "utf8", (e?: Error | null) => callback(e ?? null));
    }
    return this.channel.write(payload, "utf8");
  }

  disconnect(): void {
    if (!this.connected) {
      throw new NodeError("ERR_IPC_DISCONNECTED", "IPC channel is already disconnected");
    }
    this.connected = false;
    if (this.channel) {
      this.channel.end();
      this.channel.destroy();
    }
    this.emit("disconnect");
  }

  kill(sig?: NodeJS.Signals | number): boolean {
    const signal = sig === 0 ? 0 : wrap.signal(sig === undefined ? "SIGTERM" : sig);
    const handle = this.#handle;
    if (handle) {
      const err = handle.kill(signal);
      if (err === 0) {
        this.killed = true;
        return true;
      }
      const name = uv.errname(err);
      if (name === "ESRCH") {
        // Already gone.
      } else if (name === "EINVAL" || name === "ENOSYS") {
        throw uv.errnoException(err, "kill");
      } else {
        this.emit("error", uv.errnoException(err, "kill"));
      }
    }
    return false;
  }

  ref(): void {
    if (this.#handle) this.#handle.ref();
  }

  unref(): void {
    if (this.#handle) this.#handle.unref();
  }

  [Symbol.dispose](): void {
    if (!this.killed) {
      this.kill();
    }
  }
}

function maybeClose(subprocess: ChildProcess): void {
  subprocess._closesGot++;
  if (subprocess._closesGot === subprocess._closesNeeded) {
    subprocess.emit("close", subprocess.exitCode, subprocess.signalCode);
  }
}

function validateTimeout(timeout: number | undefined): void {
  if (timeout != null && !(Number.isInteger(timeout) && timeout >= 0)) {
    throw outOfRange("timeout", "an unsigned integer", timeout);
  }
}

function sanitizeKillSignal(killSignal: NodeJS.Signals | number | undefined): number {
  return wrap.signal(killSignal === undefined ? "SIGTERM" : killSignal);
}

export function spawn(command: string, options?: SpawnOptions): ChildProcess;
export function spawn(command: string, args: readonly string[], options?: SpawnOptions): ChildProcess;
export function spawn(file: string, args?: readonly string[] | SpawnOptions, options?: SpawnOptions): ChildProcess {
  let list: readonly string[] | undefined;
  let opts: SpawnOptions;
  if (Array.isArray(args)) {
    list = args;
    opts = options ?? {};
  } else {
    list = undefined;
    opts = (args as SpawnOptions | undefined) ?? {};
  }
  const n = normalizeSpawnArguments(file, list, opts);
  validateTimeout(opts.timeout);
  const killSignal = sanitizeKillSignal(opts.killSignal);
  const { stdio, ipcFd } = validStdio(opts.stdio ?? "pipe");
  if (ipcFd !== -1) {
    const serialization = opts.serialization ?? "json";
    if (!n.hasEnv) {
      for (const key in process.env) {
        const val = process.env[key];
        if (val !== undefined) n.envPairs.push(`${key}=${val}`);
      }
      n.hasEnv = true;
    }
    n.envPairs.push(`NODE_CHANNEL_FD=${ipcFd}`);
    n.envPairs.push(`NODE_CHANNEL_SERIALIZATION_MODE=${serialization}`);
  }
  const child = new ChildProcess();
  child._spawnNormalized(n, stdio, ipcFd);
  const timeout = opts.timeout ?? 0;
  if (timeout > 0) {
    let timer: ReturnType<typeof setTimeout> | null = setTimeout(() => {
      if (timer) {
        try {
          child.kill(killSignal);
        } catch (err) {
          child.emit("error", err as Error);
        }
        timer = null;
      }
    }, timeout);
    child.once("close", () => {
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
    });
  }
  const signal = opts.signal;
  if (signal) {
    const onAbort = () => abortChildProcess(child, killSignal, signal.reason);
    if (signal.aborted) process.nextTick(onAbort);
    else {
      signal.addEventListener("abort", onAbort, { once: true });
      child.once("exit", () => signal.removeEventListener("abort", onAbort));
    }
  }
  return child;
}

function abortChildProcess(child: ChildProcess, killSignal: number, reason: unknown): void {
  try {
    if (child.kill(killSignal)) {
      const err: Error = new AbortError(undefined, { cause: reason });
      child.emit("error", err);
    }
  } catch (err) {
    child.emit("error", err as Error);
  }
}

type ExecCallback<T> = (error: ExecException | null, stdout: T, stderr: T) => void;
// The callback as `execFile` holds it, whichever of the two it was written as:
// which one is settled by the encoding, and both are handed what they take.
type AnyCallback = (error: ExecException | null, stdout: any, stderr: any) => void;

const MAX_BUFFER = 1024 * 1024;

function execFileWith(
  file: string,
  args: readonly string[],
  options: ExecFileOptions,
  callback: AnyCallback | undefined,
): ChildProcess {
  const maxBuffer = options.maxBuffer ?? MAX_BUFFER;
  validateTimeout(options.timeout);
  if (typeof maxBuffer !== "number" || maxBuffer < 0 || Number.isNaN(maxBuffer)) {
    throw outOfRange("options.maxBuffer", "a positive number", maxBuffer);
  }
  const killSignal = sanitizeKillSignal(options.killSignal);
  const child = spawn(file, args, {
    cwd: options.cwd,
    env: options.env,
    gid: options.gid,
    shell: options.shell,
    signal: options.signal,
    uid: options.uid,
    windowsHide: !!options.windowsHide,
    windowsVerbatimArguments: !!options.windowsVerbatimArguments,
  });

  const enc = options.encoding === undefined ? "utf8" : options.encoding;
  const encoding: BufferEncoding | null = enc !== null && enc !== "buffer" && Buffer.isEncoding(enc) ? enc : null;
  const stdoutText: string[] = [];
  const stderrText: string[] = [];
  const stdoutBytes: Buffer[] = [];
  const stderrBytes: Buffer[] = [];
  let stdoutLen = 0;
  let stderrLen = 0;
  let killed = false;
  let exited = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let ex: Error | null = null;
  let cmd = file;

  const exithandler = (code: number | null, signal: string | null): void => {
    if (exited) return;
    exited = true;
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!callback) return;
    const stdout = encoding ? stdoutText.join("") : Buffer.concat(stdoutBytes);
    const stderr = encoding ? stderrText.join("") : Buffer.concat(stderrBytes);
    if (!ex && code === 0 && signal === null) {
      callback(null, stdout, stderr);
      return;
    }
    if (args.length) cmd += ` ${args.join(" ")}`;
    let failure: ExecException;
    if (ex) {
      // node hands over the error it had with `cmd` set on it. That error is
      // a system error or one of node's own classes, neither of which is this
      // one, so what it carries is copied across.
      const had = ex as NodeJS.ErrnoException;
      failure = new ExecException(had.message);
      failure.name = had.name;
      failure.code = had.code;
      failure.errno = had.errno;
      failure.syscall = had.syscall;
      failure.path = had.path;
      failure.spawnargs = had.spawnargs;
    } else {
      failure = new ExecException(`Command failed: ${cmd}\n${stderr.toString()}`);
      failure.code = code !== null && code < 0 ? uv.errname(code) : code ?? undefined;
      failure.killed = child.killed || killed;
      failure.signal = signal;
    }
    failure.cmd = cmd;
    callback(failure, stdout, stderr);
  };

  const kill = (): void => {
    if (child.stdio[1]) child.stdout.destroy();
    if (child.stdio[2]) child.stderr.destroy();
    killed = true;
    try {
      child.kill(killSignal);
    } catch (e) {
      ex = e as Error;
      exithandler(null, null);
    }
  };

  const timeout = options.timeout ?? 0;
  if (timeout > 0) {
    timer = setTimeout(() => {
      kill();
      timer = null;
    }, timeout);
  }

  if (child.stdio[1]) {
    const out = child.stdout;
    if (encoding) out.setEncoding(encoding);
    out.on("data", (chunk: string | Buffer) => {
      const length = typeof chunk === "string" ? Buffer.byteLength(chunk, encoding ?? "utf8") : chunk.length;
      stdoutLen += length;
      if (maxBuffer !== Infinity && stdoutLen > maxBuffer) {
        const keep = maxBuffer - (stdoutLen - length);
        if (typeof chunk === "string") stdoutText.push(chunk.slice(0, keep));
        else stdoutBytes.push(chunk.subarray(0, keep));
        ex = new NodeRangeError("ERR_CHILD_PROCESS_STDIO_MAXBUFFER", "stdout maxBuffer length exceeded");
        kill();
      } else if (typeof chunk === "string") stdoutText.push(chunk);
      else stdoutBytes.push(chunk);
    });
  }

  if (child.stdio[2]) {
    const err = child.stderr;
    if (encoding) err.setEncoding(encoding);
    err.on("data", (chunk: string | Buffer) => {
      const length = typeof chunk === "string" ? Buffer.byteLength(chunk, encoding ?? "utf8") : chunk.length;
      stderrLen += length;
      if (maxBuffer !== Infinity && stderrLen > maxBuffer) {
        const keep = maxBuffer - (stderrLen - length);
        if (typeof chunk === "string") stderrText.push(chunk.slice(0, keep));
        else stderrBytes.push(chunk.subarray(0, keep));
        ex = new NodeRangeError("ERR_CHILD_PROCESS_STDIO_MAXBUFFER", "stderr maxBuffer length exceeded");
        kill();
      } else if (typeof chunk === "string") stderrText.push(chunk);
      else stderrBytes.push(chunk);
    });
  }

  child.addListener("close", exithandler);
  child.addListener("error", (e: Error) => {
    ex = e;
    if (child.stdio[1]) child.stdout.destroy();
    if (child.stdio[2]) child.stderr.destroy();
    exithandler(null, null);
  });
  return child;
}

export function execFile(file: string, callback?: ExecCallback<string>): ChildProcess;
export function execFile(file: string, args: readonly string[] | undefined | null, callback?: ExecCallback<string>): ChildProcess;
export function execFile(file: string, options: ExecFileOptions & { encoding: "buffer" | null }, callback?: ExecCallback<Buffer>): ChildProcess;
export function execFile(file: string, options: ExecFileOptions | undefined | null, callback?: ExecCallback<string>): ChildProcess;
export function execFile(
  file: string,
  args: readonly string[] | undefined | null,
  options: ExecFileOptions & { encoding: "buffer" | null },
  callback?: ExecCallback<Buffer>,
): ChildProcess;
export function execFile(
  file: string,
  args: readonly string[] | undefined | null,
  options: ExecFileOptions | undefined | null,
  callback?: ExecCallback<string>,
): ChildProcess;
export function execFile(
  file: string,
  args?: readonly string[] | ExecFileOptions | AnyCallback | null,
  options?: ExecFileOptions | AnyCallback | null,
  callback?: AnyCallback,
): ChildProcess {
  let list: readonly string[] = [];
  let opts: ExecFileOptions | null | undefined = null;
  let cb: AnyCallback | undefined = callback;
  if (Array.isArray(args)) {
    list = args;
    if (typeof options === "function") cb = options;
    else opts = options;
  } else if (typeof args === "function") {
    cb = args;
  } else {
    opts = args;
    if (typeof options === "function") cb = options;
  }
  return execFileWith(file, list, opts ?? {}, cb);
}

export function exec(command: string, callback?: ExecCallback<string>): ChildProcess;
export function exec(command: string, options: ExecOptions & { encoding: "buffer" | null }, callback?: ExecCallback<Buffer>): ChildProcess;
export function exec(command: string, options: ExecOptions | undefined | null, callback?: ExecCallback<string>): ChildProcess;
export function exec(command: string, options?: ExecOptions | AnyCallback | null, callback?: AnyCallback): ChildProcess {
  if (typeof command !== "string") throw invalidArgType("command", "string", command);
  let opts: ExecOptions = {};
  let cb = callback;
  if (typeof options === "function") cb = options;
  else if (options) opts = options;
  return execFileWith(command, [], { ...opts, shell: typeof opts.shell === "string" ? opts.shell : true }, cb);
}

export function fork(modulePath: string, options?: ForkOptions): ChildProcess;
export function fork(modulePath: string, args?: readonly string[], options?: ForkOptions): ChildProcess;
export function fork(
  modulePath: string,
  args?: readonly string[] | ForkOptions,
  options?: ForkOptions,
): ChildProcess {
  if (typeof modulePath !== "string") throw invalidArgType("modulePath", "string", modulePath);
  let list: readonly string[] = [];
  let opts: ForkOptions = {};
  if (Array.isArray(args)) {
    list = args;
    opts = options ?? {};
  } else if (args != null && typeof args === "object") {
    opts = args as ForkOptions;
  }
  const execPath = opts.execPath || process.execPath;
  const execArgv = opts.execArgv ?? process.execArgv;
  const fullArgs: string[] = [...execArgv, modulePath, ...list];
  let stdio: StdioOptions;
  if (typeof opts.stdio === "string") {
    stdio = [opts.stdio, opts.stdio, opts.stdio, "ipc"];
  } else if (!Array.isArray(opts.stdio)) {
    const mode: IOType = opts.silent ? "pipe" : "inherit";
    stdio = [mode, mode, mode, "ipc"];
  } else {
    if (!opts.stdio.includes("ipc")) {
      throw new NodeError("ERR_CHILD_PROCESS_IPC_REQUIRED", "Forked processes must have an IPC channel");
    }
    stdio = opts.stdio;
  }
  return spawn(execPath, fullArgs, {
    cwd: opts.cwd,
    env: opts.env,
    uid: opts.uid,
    gid: opts.gid,
    detached: opts.detached,
    windowsVerbatimArguments: opts.windowsVerbatimArguments,
    signal: opts.signal,
    timeout: opts.timeout,
    killSignal: opts.killSignal,
    serialization: opts.serialization,
    shell: false,
    stdio,
  });
}
