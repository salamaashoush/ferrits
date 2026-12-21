// `node:cluster` — pure TypeScript implementation of Node's Cluster API
// built over `EventEmitter` (`node:events`) and `spawn` (`node:child_process`).

import { EventEmitter } from "./events.ts";
import { ChildProcess, spawn, type SpawnOptions, type StdioOptions } from "./child_process.ts";
import { NodeError } from "./internal/errors.ts";

export const SCHED_NONE = 1;
export const SCHED_RR = 2;

const uniqueId = process.env["NODE_UNIQUE_ID"];
export const isWorker: boolean = Boolean(uniqueId);
export const isPrimary: boolean = !isWorker;
export const isMaster: boolean = isPrimary;

function initialSchedulingPolicy(): number {
  const envPolicy = process.env["NODE_CLUSTER_SCHED_POLICY"];
  if (envPolicy === "none") return SCHED_NONE;
  if (envPolicy === "rr") return SCHED_RR;
  return process.platform === "win32" ? SCHED_NONE : SCHED_RR;
}

export let schedulingPolicy: number = initialSchedulingPolicy();

export interface ClusterSettings {
  execArgv?: string[] | undefined;
  exec?: string | undefined;
  args?: readonly string[] | undefined;
  cwd?: string | undefined;
  silent?: boolean | undefined;
  stdio?: StdioOptions | undefined;
  uid?: number | undefined;
  gid?: number | undefined;
  inspectPort?: number | (() => number) | undefined;
  serialization?: "json" | "advanced" | undefined;
  windowsHide?: boolean | undefined;
}

export interface WorkerOptions {
  id?: number | undefined;
  process?: ChildProcess | undefined;
  state?: string | undefined;
}

export interface Address {
  address: string;
  port: number;
  addressType: 4 | 6 | -1 | "udp4" | "udp6";
}

export interface MessageOptions {
  keepOpen?: boolean | undefined;
}

export interface WorkerEventMap {
  disconnect: [];
  error: [error: Error];
  exit: [code: number | null, signal: string | null];
  listening: [address: Address];
  message: [message: unknown, handle: unknown];
  online: [];
}

type ClusterListener = (...args: any[]) => void;

const clusterEmitter = new EventEmitter();

export const settings: ClusterSettings = {};
export const workers: Record<string, Worker> = {};

let initialized = false;
let nextWorkerId = 0;
const disconnectCallbacks: Array<() => void> = [];

function flushDisconnectCallbacks(): void {
  if (disconnectCallbacks.length === 0) return;
  if (Object.keys(workers).length > 0) return;
  const pending = disconnectCallbacks.splice(0, disconnectCallbacks.length);
  process.nextTick(() => {
    for (let i = 0; i < pending.length; i++) {
      pending[i]!();
    }
  });
}

export class Worker extends EventEmitter<WorkerEventMap> {
  id: number;
  process: ChildProcess | undefined;
  state: string;
  exitedAfterDisconnect: boolean | undefined = undefined;
  #connected: boolean;
  #dead: boolean;

  constructor(options?: WorkerOptions) {
    super();
    this.id = options?.id !== undefined ? options.id : 0;
    this.state = options?.state ?? "none";
    this.process = options?.process;
    this.#dead = this.state === "dead";
    this.#connected = this.process !== undefined && !this.#dead && this.state !== "disconnected";
  }

  isConnected(): boolean {
    return this.#connected && !this.isDead();
  }

  isDead(): boolean {
    if (this.#dead) return true;
    const proc = this.process;
    if (proc !== undefined) {
      return proc.exitCode !== null || proc.signalCode !== null;
    }
    return this.state === "dead";
  }

  send(
    _message: unknown,
    sendHandle?: unknown,
    options?: MessageOptions | ((error: Error | null) => void),
    callback?: (error: Error | null) => void,
  ): boolean {
    let cb: ((error: Error | null) => void) | undefined = callback;
    if (typeof sendHandle === "function") {
      cb = sendHandle as (error: Error | null) => void;
    } else if (typeof options === "function") {
      cb = options;
    }
    if (cb !== undefined) {
      const fn = cb;
      const err = new NodeError("ERR_IPC_CHANNEL_CLOSED", "Channel closed");
      process.nextTick(() => fn(err));
    }
    return false;
  }

  kill(signal?: NodeJS.Signals | number): void {
    this.exitedAfterDisconnect = true;
    const proc = this.process;
    if (proc !== undefined) {
      proc.kill(signal ?? "SIGTERM");
    } else {
      this.#connected = false;
      this.#dead = true;
      this.state = "dead";
    }
  }

  destroy(signal?: NodeJS.Signals | number): void {
    this.kill(signal);
  }

  disconnect(): this {
    this.exitedAfterDisconnect = true;
    if (this.#connected) {
      this.#connected = false;
      this.state = "disconnected";
      this.emit("disconnect");
      clusterEmitter.emit("disconnect", this);
    }
    const proc = this.process;
    if (proc !== undefined && proc.exitCode === null && proc.signalCode === null) {
      proc.kill("SIGTERM");
    }
    return this;
  }

  _markOnline(): void {
    if (this.#dead || this.state !== "none") return;
    this.state = "online";
    this.emit("online");
    clusterEmitter.emit("online", this);
  }

  _markExited(code: number | null, signal: string | null): void {
    if (this.exitedAfterDisconnect === undefined) {
      this.exitedAfterDisconnect = false;
    }
    if (this.#connected) {
      this.#connected = false;
      this.state = "disconnected";
      this.emit("disconnect");
      clusterEmitter.emit("disconnect", this);
    }
    this.#dead = true;
    this.state = "dead";
    delete workers[String(this.id)];
    this.emit("exit", code, signal);
    clusterEmitter.emit("exit", this, code, signal);
    flushDisconnectCallbacks();
  }
}

export const worker: Worker | undefined =
  uniqueId !== undefined && uniqueId !== ""
    ? new Worker({ id: Number(uniqueId) || 0, state: "online" })
    : undefined;

export function setupPrimary(opts?: ClusterSettings): void {
  if (!isPrimary) {
    throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "cluster.setupPrimary() can only be called from the primary process");
  }
  const prevArgs = settings.args;
  const prevExec = settings.exec;
  const prevExecArgv = settings.execArgv;
  const prevSilent = settings.silent;
  const defaultExec = process.argv.length > 1 ? process.argv[1] : undefined;

  settings.args = opts?.args !== undefined ? opts.args.slice() : prevArgs ?? process.argv.slice(2);
  settings.exec = opts?.exec !== undefined ? opts.exec : prevExec ?? defaultExec;
  settings.execArgv = opts?.execArgv !== undefined ? opts.execArgv.slice() : prevExecArgv ?? process.execArgv.slice();
  settings.silent = opts?.silent !== undefined ? opts.silent : prevSilent ?? false;

  if (opts !== undefined) {
    if (opts.cwd !== undefined) settings.cwd = opts.cwd;
    if (opts.stdio !== undefined) settings.stdio = opts.stdio;
    if (opts.uid !== undefined) settings.uid = opts.uid;
    if (opts.gid !== undefined) settings.gid = opts.gid;
    if (opts.inspectPort !== undefined) settings.inspectPort = opts.inspectPort;
    if (opts.serialization !== undefined) settings.serialization = opts.serialization;
    if (opts.windowsHide !== undefined) settings.windowsHide = opts.windowsHide;
  }

  initialized = true;
  clusterEmitter.emit("setup", settings);
}

export function setupMaster(opts?: ClusterSettings): void {
  setupPrimary(opts);
}

export function fork(env?: Record<string, string | undefined>): Worker {
  if (!isPrimary) {
    throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "cluster.fork() can only be called from the primary process");
  }
  if (!initialized) {
    setupPrimary();
  }

  const id = ++nextWorkerId;
  const childEnv: Record<string, string | undefined> = {};
  for (const key in process.env) {
    childEnv[key] = process.env[key];
  }
  if (env !== undefined) {
    for (const key in env) {
      childEnv[key] = env[key];
    }
  }
  childEnv["NODE_UNIQUE_ID"] = String(id);

  const fallbackExec =
    process.argv.length > 1
      ? process.argv[1]!
      : process.argv.length > 0
        ? process.argv[0]!
        : "";
  const execPath = settings.exec ?? fallbackExec;
  const workerArgs: string[] = settings.args !== undefined ? settings.args.slice() : process.argv.slice(2);

  const spawnOpts: SpawnOptions = {
    cwd: settings.cwd,
    env: childEnv,
    stdio: settings.stdio ?? (settings.silent ? "pipe" : "inherit"),
    uid: settings.uid,
    gid: settings.gid,
    windowsHide: settings.windowsHide,
    serialization: settings.serialization,
  };

  const proc = spawn(execPath, workerArgs, spawnOpts);
  const w = new Worker({ id, process: proc, state: "none" });
  workers[String(id)] = w;

  proc.once("spawn", () => {
    w._markOnline();
  });

  proc.on("error", (err: Error) => {
    w.emit("error", err);
  });

  proc.once("exit", (code: number | null, signal: string | null) => {
    w._markExited(code, signal);
  });

  clusterEmitter.emit("fork", w);
  return w;
}

export function disconnect(callback?: () => void): void {
  if (!isPrimary) {
    throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "cluster.disconnect() can only be called from the primary process");
  }
  if (callback !== undefined) {
    disconnectCallbacks.push(callback);
  }
  const keys = Object.keys(workers);
  if (keys.length === 0) {
    flushDisconnectCallbacks();
    return;
  }
  for (let i = 0; i < keys.length; i++) {
    const w = workers[keys[i]!];
    if (w !== undefined) {
      w.disconnect();
    }
  }
  flushDisconnectCallbacks();
}

export function on(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.on(eventName, listener);
}

export function once(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.once(eventName, listener);
}

export function off(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.off(eventName, listener);
}

export function emit(eventName: string | symbol, ...args: unknown[]): boolean {
  return clusterEmitter.emit(eventName, ...args);
}

export function addListener(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.addListener(eventName, listener);
}

export function removeListener(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.removeListener(eventName, listener);
}

export function removeAllListeners(eventName?: string | symbol): EventEmitter {
  return clusterEmitter.removeAllListeners(eventName);
}

export function listeners(eventName: string | symbol): ClusterListener[] {
  return clusterEmitter.listeners(eventName);
}

export function rawListeners(eventName: string | symbol): ClusterListener[] {
  return clusterEmitter.rawListeners(eventName);
}

export function eventNames(): (string | symbol)[] {
  return clusterEmitter.eventNames();
}

export function listenerCount(eventName: string | symbol, listener?: ClusterListener): number {
  return clusterEmitter.listenerCount(eventName, listener);
}

export function setMaxListeners(n: number): EventEmitter {
  return clusterEmitter.setMaxListeners(n);
}

export function getMaxListeners(): number {
  return clusterEmitter.getMaxListeners();
}

export function prependListener(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.prependListener(eventName, listener);
}

export function prependOnceListener(eventName: string | symbol, listener: ClusterListener): EventEmitter {
  return clusterEmitter.prependOnceListener(eventName, listener);
}
