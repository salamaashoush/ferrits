// `node:vfs` — pure TypeScript implementation of Node 27's Virtual File System
// (`VirtualProvider`, `MemoryProvider`, `RealFSProvider`, `ComposableProvider`,
// `ZipProvider`, `VirtualFileSystem`, `create`, `vfsBase`, `registerProvider`).

import * as fs from "node:fs";
import * as os from "node:os";
import { EventEmitter } from "./events.ts";
import { Readable, Writable } from "./stream.ts";
import { invalidArgType, outOfRange } from "./internal/errors.ts";

// ============================================================================
// Constants & Error Helpers
// ============================================================================

const S_IFMT = 0o170000;
const S_IFREG = 0o100000;
const S_IFDIR = 0o040000;
const S_IFLNK = 0o120000;
const S_IFBLK = 0o060000;
const S_IFCHR = 0o020000;
const S_IFIFO = 0o010000;
const S_IFSOCK = 0o140000;

const DEFAULT_FILE_MODE = S_IFREG | 0o644;
const DEFAULT_DIR_MODE = S_IFDIR | 0o755;
const DEFAULT_SYMLINK_MODE = S_IFLNK | 0o777;

const MAX_SYMLINK_DEPTH = 40;
const FIRST_VIRTUAL_FD = 0x40000000;

export class VfsErrnoError extends Error {
  code: string;
  errno: number;
  syscall: string;
  path: string | undefined;

  constructor(code: string, errno: number, description: string, syscall: string, path?: string) {
    const msg = path !== undefined
      ? `${code}: ${description}, ${syscall} '${path}'`
      : `${code}: ${description}, ${syscall}`;
    super(msg);
    this.code = code;
    this.errno = errno;
    this.syscall = syscall;
    this.path = path;
  }
}

function createENOENT(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("ENOENT", -2, "no such file or directory", syscall, path);
}

function createEEXIST(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("EEXIST", -17, "file already exists", syscall, path);
}

function createENOTDIR(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("ENOTDIR", -20, "not a directory", syscall, path);
}

function createEISDIR(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("EISDIR", -21, "illegal operation on a directory", syscall, path);
}

function createEINVAL(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("EINVAL", -22, "invalid argument", syscall, path);
}

function createEBADF(syscall: string): VfsErrnoError {
  return new VfsErrnoError("EBADF", -9, "bad file descriptor", syscall);
}

function createEROFS(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("EROFS", -30, "read-only file system", syscall, path);
}

function createENOTEMPTY(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("ENOTEMPTY", -39, "directory not empty", syscall, path);
}

function createELOOP(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("ELOOP", -40, "too many levels of symbolic links", syscall, path);
}

function createENOSYS(syscall: string, path?: string): VfsErrnoError {
  return new VfsErrnoError("ENOSYS", -38, "function not implemented", syscall, path);
}

// ============================================================================
// POSIX Path Utilities
// ============================================================================

function normalizePosix(input: string): string {
  const replaced = input.replaceAll("\\", "/");
  const rawParts = replaced.split("/");
  const stack: string[] = [];
  for (let i = 0; i < rawParts.length; i++) {
    const part = rawParts[i]!;
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (stack.length > 0) stack.pop();
    } else {
      stack.push(part);
    }
  }
  return "/" + stack.join("/");
}

function dirnamePosix(p: string): string {
  const norm = normalizePosix(p);
  if (norm === "/") return "/";
  const idx = norm.lastIndexOf("/");
  return idx <= 0 ? "/" : norm.slice(0, idx);
}

function basenamePosix(p: string): string {
  const norm = normalizePosix(p);
  if (norm === "/") return "";
  const idx = norm.lastIndexOf("/");
  return norm.slice(idx + 1);
}

function joinPosix(a: string, b: string): string {
  if (b.startsWith("/")) return normalizePosix(b);
  return normalizePosix(a === "/" ? "/" + b : a + "/" + b);
}

function pathToString(p: string | URL): string {
  if (typeof p === "string") return p;
  if (p instanceof URL) return decodeURIComponent(p.pathname);
  return String(p);
}

// ============================================================================
// Option Types & Shared Shapes
// ============================================================================

export interface VfsOptions {
  emitExperimentalWarning?: boolean | undefined;
  mountPoint?: string | undefined;
}

export interface StatOptions {
  bigint?: boolean | undefined;
  throwIfNoEntry?: boolean | undefined;
}

export interface ReadFileOptions {
  encoding?: string | null | undefined;
  flag?: string | undefined;
}

export interface WriteFileOptions {
  encoding?: string | null | undefined;
  mode?: number | undefined;
  flag?: string | undefined;
}

export interface ReaddirOptions {
  encoding?: string | null | undefined;
  withFileTypes?: boolean | undefined;
  recursive?: boolean | undefined;
}

export interface MkdirOptions {
  recursive?: boolean | undefined;
  mode?: number | undefined;
}

export interface RmOptions {
  force?: boolean | undefined;
  recursive?: boolean | undefined;
  maxRetries?: number | undefined;
  retryDelay?: number | undefined;
}

export interface WatchOptions {
  persistent?: boolean | undefined;
  recursive?: boolean | undefined;
  encoding?: string | undefined;
}

export interface WatchFileOptions {
  bigint?: boolean | undefined;
  persistent?: boolean | undefined;
  interval?: number | undefined;
}

export interface ReadStreamOptions {
  flags?: string | undefined;
  encoding?: string | null | undefined;
  mode?: number | undefined;
  autoClose?: boolean | undefined;
  emitClose?: boolean | undefined;
  start?: number | undefined;
  end?: number | undefined;
  highWaterMark?: number | undefined;
}

export interface WriteStreamOptions {
  flags?: string | undefined;
  encoding?: string | undefined;
  mode?: number | undefined;
  autoClose?: boolean | undefined;
  emitClose?: boolean | undefined;
  start?: number | undefined;
  highWaterMark?: number | undefined;
}

export interface OpenAsBlobOptions {
  type?: string | undefined;
}

export interface MkstempResult {
  path: string;
  fd: number;
}

export interface RegisteredProviderEntry {
  name: string;
  canHandle: (input: unknown) => boolean;
  create: (input: unknown, options?: unknown) => VirtualProvider;
}

export interface EncodingOptions {
  encoding?: string | null | undefined;
}

type PathLike = string | URL;
type FileData = string | Uint8Array;
type EncodingOption = string | null | undefined;
type WatchListener = (eventType: string, filename: string | null) => void;
type StatWatchListener = (curr: VfsStats, prev: VfsStats) => void;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder("utf-8");

function toBytes(data: FileData, encoding?: EncodingOption): Uint8Array {
  if (typeof data === "string") {
    if (encoding && encoding !== "utf8" && encoding !== "utf-8") {
      return Buffer.from(data, encoding as BufferEncoding);
    }
    return textEncoder.encode(data);
  }
  const copy = new Uint8Array(data.byteLength);
  copy.set(data);
  return copy;
}

function decodeBuffer(bytes: Uint8Array, encoding?: EncodingOption): Buffer | string {
  const buf = Buffer.from(bytes);
  if (!encoding) return buf;
  if (encoding === "utf8" || encoding === "utf-8") {
    return textDecoder.decode(bytes);
  }
  return buf.toString(encoding as BufferEncoding);
}

function extractEncoding(options?: EncodingOption | { encoding?: EncodingOption }): string | null {
  if (options === undefined || options === null) return null;
  if (typeof options === "string") return options;
  return options.encoding ?? null;
}

function toTimestampMs(v: number | Date): number {
  return v instanceof Date ? v.getTime() : v * 1000;
}

function randomSuffix(len: number): string {
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
  let out = "";
  for (let i = 0; i < len; i++) {
    const idx = Math.floor(Math.random() * chars.length);
    out += chars.charAt(idx);
  }
  return out;
}

// ============================================================================
// VfsStats, VfsDirent, VfsDir, VfsWatcher, VfsFileEntry
// ============================================================================

export class VfsStats {
  dev: number;
  ino: number;
  mode: number;
  nlink: number;
  uid: number;
  gid: number;
  rdev: number;
  size: number;
  blksize: number;
  blocks: number;
  atimeMs: number;
  mtimeMs: number;
  ctimeMs: number;
  birthtimeMs: number;

  constructor(
    mode: number,
    size: number,
    ino: number,
    nlink: number,
    uid: number,
    gid: number,
    atimeMs: number,
    mtimeMs: number,
    ctimeMs: number,
    birthtimeMs: number,
  ) {
    this.dev = 0;
    this.ino = ino;
    this.mode = mode;
    this.nlink = nlink;
    this.uid = uid;
    this.gid = gid;
    this.rdev = 0;
    this.size = size;
    this.blksize = 4096;
    this.blocks = Math.ceil(size / 512);
    this.atimeMs = atimeMs;
    this.mtimeMs = mtimeMs;
    this.ctimeMs = ctimeMs;
    this.birthtimeMs = birthtimeMs;
  }

  get atime(): Date { return new Date(this.atimeMs); }
  get mtime(): Date { return new Date(this.mtimeMs); }
  get ctime(): Date { return new Date(this.ctimeMs); }
  get birthtime(): Date { return new Date(this.birthtimeMs); }

  isFile(): boolean { return (this.mode & S_IFMT) === S_IFREG; }
  isDirectory(): boolean { return (this.mode & S_IFMT) === S_IFDIR; }
  isSymbolicLink(): boolean { return (this.mode & S_IFMT) === S_IFLNK; }
  isBlockDevice(): boolean { return (this.mode & S_IFMT) === S_IFBLK; }
  isCharacterDevice(): boolean { return (this.mode & S_IFMT) === S_IFCHR; }
  isFIFO(): boolean { return (this.mode & S_IFMT) === S_IFIFO; }
  isSocket(): boolean { return (this.mode & S_IFMT) === S_IFSOCK; }
}

function statsFromReal(st: fs.Stats): VfsStats {
  return new VfsStats(
    st.mode,
    st.size,
    st.ino,
    st.nlink,
    st.uid,
    st.gid,
    st.atimeMs,
    st.mtimeMs,
    st.ctimeMs,
    st.birthtimeMs,
  );
}

export class VfsDirent {
  readonly name: string;
  readonly parentPath: string;
  readonly path: string;
  #mode: number;

  constructor(name: string, parentPath: string, mode: number) {
    this.name = name;
    this.parentPath = parentPath;
    this.path = parentPath;
    this.#mode = mode;
  }

  isFile(): boolean { return (this.#mode & S_IFMT) === S_IFREG; }
  isDirectory(): boolean { return (this.#mode & S_IFMT) === S_IFDIR; }
  isSymbolicLink(): boolean { return (this.#mode & S_IFMT) === S_IFLNK; }
  isBlockDevice(): boolean { return (this.#mode & S_IFMT) === S_IFBLK; }
  isCharacterDevice(): boolean { return (this.#mode & S_IFMT) === S_IFCHR; }
  isFIFO(): boolean { return (this.#mode & S_IFMT) === S_IFIFO; }
  isSocket(): boolean { return (this.#mode & S_IFMT) === S_IFSOCK; }
}

export class VfsDir {
  readonly path: string;
  #entries: VfsDirent[];
  #index = 0;
  #closed = false;

  constructor(dirPath: string, entries: VfsDirent[]) {
    this.path = dirPath;
    this.#entries = entries;
  }

  readSync(): VfsDirent | null {
    if (this.#closed) throw createEBADF("readdir");
    if (this.#index >= this.#entries.length) return null;
    return this.#entries[this.#index++]!;
  }

  async read(): Promise<VfsDirent | null> {
    return this.readSync();
  }

  closeSync(): void {
    this.#closed = true;
  }

  async close(): Promise<void> {
    this.closeSync();
  }

  [Symbol.dispose](): void {
    this.closeSync();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    this.closeSync();
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<VfsDirent, void, unknown> {
    try {
      while (!this.#closed) {
        const entry = this.readSync();
        if (entry === null) break;
        yield entry;
      }
    } finally {
      this.closeSync();
    }
  }
}

export class VfsWatcher extends EventEmitter {
  #closed = false;
  #onClose: (() => void) | null;

  constructor(onClose?: () => void) {
    super();
    this.#onClose = onClose ?? null;
  }

  close(): void {
    if (this.#closed) return;
    this.#closed = true;
    if (this.#onClose !== null) {
      const fn = this.#onClose;
      this.#onClose = null;
      fn();
    }
    this.emit("close");
  }

  ref(): this { return this; }
  unref(): this { return this; }

  [Symbol.dispose](): void {
    this.close();
  }
}

export interface VfsWatchEvent {
  eventType: string;
  filename: string | null;
}

export interface VfsFileHandleLike {
  readonly path: string;
  readonly flags: string;
  readonly mode: number;
  readonly closed: boolean;
  position: number;
  readSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number;
  read(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesRead: number; buffer: Uint8Array }>;
  writeSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number;
  write(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesWritten: number; buffer: Uint8Array }>;
  readFileSync(encoding?: EncodingOption): Buffer | string;
  readFile(encoding?: EncodingOption): Promise<Buffer | string>;
  writeFileSync(data: FileData, encoding?: EncodingOption): void;
  writeFile(data: FileData, encoding?: EncodingOption): Promise<void>;
  statSync(options?: StatOptions): VfsStats;
  stat(options?: StatOptions): Promise<VfsStats>;
  truncateSync(len?: number): void;
  truncate(len?: number): Promise<void>;
  closeSync(): void;
  close(): Promise<void>;
  [Symbol.dispose](): void;
  [Symbol.asyncDispose](): Promise<void>;
}

// ============================================================================
// VirtualProvider (base class — 44 prototype members)
// ============================================================================

export class VirtualProvider {
  get readonly(): boolean {
    return false;
  }

  get supportsSymlinks(): boolean {
    return false;
  }

  get supportsWatch(): boolean {
    return false;
  }

  openSync(path: string, _flags?: string | number, _mode?: number): VfsFileHandleLike {
    throw createENOSYS("open", path);
  }

  async open(path: string, flags?: string | number, mode?: number): Promise<VfsFileHandleLike> {
    return this.openSync(path, flags, mode);
  }

  statSync(path: string, _options?: StatOptions): VfsStats {
    throw createENOSYS("stat", path);
  }

  async stat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.statSync(path, options);
  }

  lstatSync(path: string, options?: StatOptions): VfsStats {
    return this.statSync(path, options);
  }

  async lstat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.lstatSync(path, options);
  }

  readdirSync(path: string, _options?: ReaddirOptions | string): string[] | VfsDirent[] {
    throw createENOSYS("scandir", path);
  }

  async readdir(path: string, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.readdirSync(path, options);
  }

  mkdirSync(path: string, _options?: MkdirOptions | number): string | undefined {
    throw createENOSYS("mkdir", path);
  }

  async mkdir(path: string, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.mkdirSync(path, options);
  }

  rmdirSync(path: string): void {
    throw createENOSYS("rmdir", path);
  }

  async rmdir(path: string): Promise<void> {
    this.rmdirSync(path);
  }

  unlinkSync(path: string): void {
    throw createENOSYS("unlink", path);
  }

  async unlink(path: string): Promise<void> {
    this.unlinkSync(path);
  }

  renameSync(oldPath: string, _newPath: string): void {
    throw createENOSYS("rename", oldPath);
  }

  async rename(oldPath: string, newPath: string): Promise<void> {
    this.renameSync(oldPath, newPath);
  }

  lchownSync(path: string, _uid: number, _gid: number): void {
    if (this.readonly) throw createEROFS("lchown", path);
    throw createENOSYS("lchown", path);
  }

  readFileSync(path: string, options?: ReadFileOptions | string): Buffer | string {
    const enc = extractEncoding(options);
    const entry = this.openSync(path, "r");
    try {
      return entry.readFileSync(enc);
    } finally {
      entry.closeSync();
    }
  }

  async readFile(path: string, options?: ReadFileOptions | string): Promise<Buffer | string> {
    const enc = extractEncoding(options);
    const entry = await this.open(path, "r");
    try {
      return await entry.readFile(enc);
    } finally {
      await entry.close();
    }
  }

  writeFileSync(path: string, data: FileData, options?: WriteFileOptions | string): void {
    if (this.readonly) throw createEROFS("open", path);
    const enc = extractEncoding(options);
    const flag = typeof options === "object" && options !== null && options.flag ? options.flag : "w";
    const mode = typeof options === "object" && options !== null ? options.mode : undefined;
    const entry = this.openSync(path, flag, mode);
    try {
      entry.writeFileSync(data, enc);
    } finally {
      entry.closeSync();
    }
  }

  async writeFile(path: string, data: FileData, options?: WriteFileOptions | string): Promise<void> {
    if (this.readonly) throw createEROFS("open", path);
    const enc = extractEncoding(options);
    const flag = typeof options === "object" && options !== null && options.flag ? options.flag : "w";
    const mode = typeof options === "object" && options !== null ? options.mode : undefined;
    const entry = await this.open(path, flag, mode);
    try {
      await entry.writeFile(data, enc);
    } finally {
      await entry.close();
    }
  }

  appendFileSync(path: string, data: FileData, options?: WriteFileOptions | string): void {
    if (this.readonly) throw createEROFS("open", path);
    const enc = extractEncoding(options);
    const flag = typeof options === "object" && options !== null && options.flag ? options.flag : "a";
    const mode = typeof options === "object" && options !== null ? options.mode : undefined;
    const entry = this.openSync(path, flag, mode);
    try {
      const bytes = toBytes(data, enc);
      entry.writeSync(bytes, 0, bytes.byteLength, null);
    } finally {
      entry.closeSync();
    }
  }

  async appendFile(path: string, data: FileData, options?: WriteFileOptions | string): Promise<void> {
    this.appendFileSync(path, data, options);
  }

  existsSync(path: string): boolean {
    try {
      this.statSync(path);
      return true;
    } catch {
      return false;
    }
  }

  async exists(path: string): Promise<boolean> {
    try {
      await this.stat(path);
      return true;
    } catch {
      return false;
    }
  }

  copyFileSync(src: string, dest: string, _mode?: number): void {
    if (this.readonly) throw createEROFS("copyfile", dest);
    const data = this.readFileSync(src);
    this.writeFileSync(dest, data);
  }

  async copyFile(src: string, dest: string, mode?: number): Promise<void> {
    this.copyFileSync(src, dest, mode);
  }

  realpathSync(path: string, _options?: EncodingOptions | string): string {
    this.statSync(path);
    return normalizePosix(path);
  }

  async realpath(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.realpathSync(path, options);
  }

  accessSync(path: string, mode?: number): void {
    this.statSync(path);
    if (mode !== undefined && (mode & 2) !== 0 && this.readonly) {
      throw createEROFS("access", path);
    }
  }

  async access(path: string, mode?: number): Promise<void> {
    this.accessSync(path, mode);
  }

  linkSync(existingPath: string, _newPath: string): void {
    throw createENOSYS("link", existingPath);
  }

  async link(existingPath: string, newPath: string): Promise<void> {
    this.linkSync(existingPath, newPath);
  }

  readlinkSync(path: string, _options?: EncodingOptions | string): string {
    throw createENOSYS("readlink", path);
  }

  async readlink(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.readlinkSync(path, options);
  }

  symlinkSync(_target: string, path: string, _type?: string): void {
    throw createENOSYS("symlink", path);
  }

  async symlink(target: string, path: string, type?: string): Promise<void> {
    this.symlinkSync(target, path, type);
  }

  watch(path: string, _options?: WatchOptions): VfsWatcher {
    throw createENOSYS("watch", path);
  }

  async *watchAsync(path: string, _options?: WatchOptions): AsyncGenerator<VfsWatchEvent, void, unknown> {
    throw createENOSYS("watch", path);
  }

  watchFile(path: string, _options?: WatchFileOptions, _listener?: StatWatchListener): void {
    throw createENOSYS("watchFile", path);
  }

  unwatchFile(path: string, _listener?: StatWatchListener): void {
    throw createENOSYS("unwatchFile", path);
  }
}

// ============================================================================
// MemoryProvider (38 prototype members)
// ============================================================================

const KIND_FILE = 1;
const KIND_DIR = 2;
const KIND_SYMLINK = 3;

class MemInode {
  kind: number;
  ino: number;
  mode: number;
  uid: number;
  gid: number;
  nlink: number;
  atimeMs: number;
  mtimeMs: number;
  ctimeMs: number;
  birthtimeMs: number;
  data: Uint8Array;
  target: string;
  children: Map<string, number>;

  constructor(kind: number, ino: number, mode: number, target: string = "") {
    const now = Date.now();
    this.kind = kind;
    this.ino = ino;
    this.mode = mode;
    this.uid = 0;
    this.gid = 0;
    this.nlink = kind === KIND_DIR ? 2 : 1;
    this.atimeMs = now;
    this.mtimeMs = now;
    this.ctimeMs = now;
    this.birthtimeMs = now;
    this.data = new Uint8Array(0);
    this.target = target;
    this.children = new Map<string, number>();
  }
}

class ResolvedNode {
  ino: number;
  parentIno: number;
  name: string;
  resolvedPath: string;

  constructor(ino: number, parentIno: number, name: string, resolvedPath: string) {
    this.ino = ino;
    this.parentIno = parentIno;
    this.name = name;
    this.resolvedPath = resolvedPath;
  }
}

class ParentEntry {
  parentIno: number;
  name: string;
  fullPath: string;

  constructor(parentIno: number, name: string, fullPath: string) {
    this.parentIno = parentIno;
    this.name = name;
    this.fullPath = fullPath;
  }
}

class MemoryFileHandle implements VfsFileHandleLike {
  readonly path: string;
  readonly flags: string;
  readonly mode: number;
  position = 0;
  #inode: MemInode;
  #closed = false;
  #canRead: boolean;
  #canWrite: boolean;
  #append: boolean;
  #onChange: ((eventType: string, path: string) => void) | null;

  constructor(
    path: string,
    flags: string,
    mode: number,
    inode: MemInode,
    canRead: boolean,
    canWrite: boolean,
    append: boolean,
    onChange: ((eventType: string, path: string) => void) | null,
  ) {
    this.path = path;
    this.flags = flags;
    this.mode = mode;
    this.#inode = inode;
    this.#canRead = canRead;
    this.#canWrite = canWrite;
    this.#append = append;
    this.#onChange = onChange;
    if (append) {
      this.position = inode.data.byteLength;
    }
  }

  get closed(): boolean {
    return this.#closed;
  }

  readSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number {
    if (this.#closed || !this.#canRead) throw createEBADF("read");
    const pos = position !== null && position >= 0 ? position : this.position;
    const data = this.#inode.data;
    if (pos >= data.byteLength) return 0;
    const avail = Math.min(length, data.byteLength - pos, buffer.byteLength - offset);
    if (avail <= 0) return 0;
    buffer.set(data.subarray(pos, pos + avail), offset);
    if (position === null || position < 0) {
      this.position = pos + avail;
    }
    this.#inode.atimeMs = Date.now();
    return avail;
  }

  async read(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesRead: number; buffer: Uint8Array }> {
    const bytesRead = this.readSync(buffer, offset, length, position);
    return { bytesRead, buffer };
  }

  writeSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number {
    if (this.#closed || !this.#canWrite) throw createEBADF("write");
    const slice = buffer.subarray(offset, offset + length);
    const pos = this.#append
      ? this.#inode.data.byteLength
      : (position !== null && position >= 0 ? position : this.position);
    const end = pos + slice.byteLength;
    if (end > this.#inode.data.byteLength) {
      const next = new Uint8Array(end);
      next.set(this.#inode.data, 0);
      this.#inode.data = next;
    }
    this.#inode.data.set(slice, pos);
    if (this.#append || position === null || position < 0) {
      this.position = end;
    }
    const now = Date.now();
    this.#inode.mtimeMs = now;
    this.#inode.ctimeMs = now;
    if (this.#onChange !== null) {
      this.#onChange("change", this.path);
    }
    return slice.byteLength;
  }

  async write(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesWritten: number; buffer: Uint8Array }> {
    const bytesWritten = this.writeSync(buffer, offset, length, position);
    return { bytesWritten, buffer };
  }

  readFileSync(encoding?: EncodingOption): Buffer | string {
    if (this.#closed || !this.#canRead) throw createEBADF("read");
    this.#inode.atimeMs = Date.now();
    return decodeBuffer(this.#inode.data, encoding);
  }

  async readFile(encoding?: EncodingOption): Promise<Buffer | string> {
    return this.readFileSync(encoding);
  }

  writeFileSync(data: FileData, encoding?: EncodingOption): void {
    if (this.#closed || !this.#canWrite) throw createEBADF("write");
    const bytes = toBytes(data, encoding);
    this.#inode.data = bytes;
    this.position = bytes.byteLength;
    const now = Date.now();
    this.#inode.mtimeMs = now;
    this.#inode.ctimeMs = now;
    if (this.#onChange !== null) {
      this.#onChange("change", this.path);
    }
  }

  async writeFile(data: FileData, encoding?: EncodingOption): Promise<void> {
    this.writeFileSync(data, encoding);
  }

  statSync(_options?: StatOptions): VfsStats {
    if (this.#closed) throw createEBADF("fstat");
    return inodeToStats(this.#inode);
  }

  async stat(options?: StatOptions): Promise<VfsStats> {
    return this.statSync(options);
  }

  truncateSync(len: number = 0): void {
    if (this.#closed || !this.#canWrite) throw createEBADF("ftruncate");
    const targetLen = len < 0 ? 0 : len;
    const next = new Uint8Array(targetLen);
    next.set(this.#inode.data.subarray(0, Math.min(targetLen, this.#inode.data.byteLength)), 0);
    this.#inode.data = next;
    const now = Date.now();
    this.#inode.mtimeMs = now;
    this.#inode.ctimeMs = now;
    if (this.#onChange !== null) {
      this.#onChange("change", this.path);
    }
  }

  async truncate(len?: number): Promise<void> {
    this.truncateSync(len);
  }

  closeSync(): void {
    this.#closed = true;
  }

  async close(): Promise<void> {
    this.closeSync();
  }

  [Symbol.dispose](): void {
    this.closeSync();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    this.closeSync();
  }
}

function inodeToStats(inode: MemInode): VfsStats {
  const size = inode.kind === KIND_FILE
    ? inode.data.byteLength
    : inode.kind === KIND_SYMLINK
      ? inode.target.length
      : 0;
  return new VfsStats(
    inode.mode,
    size,
    inode.ino,
    inode.nlink,
    inode.uid,
    inode.gid,
    inode.atimeMs,
    inode.mtimeMs,
    inode.ctimeMs,
    inode.birthtimeMs,
  );
}

interface WatcherReg {
  path: string;
  recursive: boolean;
  watcher: VfsWatcher;
}

interface StatWatchReg {
  path: string;
  listener: StatWatchListener;
  lastStats: VfsStats;
}

function parseOpenFlags(flags?: string | number): {
  str: string;
  read: boolean;
  write: boolean;
  create: boolean;
  trunc: boolean;
  excl: boolean;
  append: boolean;
} {
  const f = typeof flags === "string" ? flags : "r";
  switch (f) {
    case "r":
    case "rs":
    case "sr":
      return { str: f, read: true, write: false, create: false, trunc: false, excl: false, append: false };
    case "r+":
    case "rs+":
    case "sr+":
      return { str: f, read: true, write: true, create: false, trunc: false, excl: false, append: false };
    case "w":
      return { str: f, read: false, write: true, create: true, trunc: true, excl: false, append: false };
    case "wx":
    case "xw":
      return { str: f, read: false, write: true, create: true, trunc: true, excl: true, append: false };
    case "w+":
      return { str: f, read: true, write: true, create: true, trunc: true, excl: false, append: false };
    case "wx+":
    case "xw+":
      return { str: f, read: true, write: true, create: true, trunc: true, excl: true, append: false };
    case "a":
    case "as":
    case "sa":
      return { str: f, read: false, write: true, create: true, trunc: false, excl: false, append: true };
    case "ax":
    case "xa":
      return { str: f, read: false, write: true, create: true, trunc: false, excl: true, append: true };
    case "a+":
    case "as+":
    case "sa+":
      return { str: f, read: true, write: true, create: true, trunc: false, excl: false, append: true };
    case "ax+":
    case "xa+":
      return { str: f, read: true, write: true, create: true, trunc: false, excl: true, append: true };
    default:
      return { str: f, read: true, write: false, create: false, trunc: false, excl: false, append: false };
  }
}

export class MemoryProvider extends VirtualProvider {
  #inodes = new Map<number, MemInode>();
  #rootIno = 1;
  #nextIno = 2;
  #readonly = false;
  #watchers: WatcherReg[] = [];
  #statWatchers: StatWatchReg[] = [];

  constructor() {
    super();
    this.#inodes.set(1, new MemInode(KIND_DIR, 1, DEFAULT_DIR_MODE, ""));
  }

  override get readonly(): boolean {
    return this.#readonly;
  }

  override get supportsWatch(): boolean {
    return true;
  }

  override get supportsSymlinks(): boolean {
    return true;
  }

  setReadOnly(): void {
    this.#readonly = true;
  }

  #getInode(ino: number): MemInode {
    return this.#inodes.get(ino)!;
  }

  #newInode(kind: number, mode: number, target: string = ""): number {
    const ino = this.#nextIno++;
    this.#inodes.set(ino, new MemInode(kind, ino, mode, target));
    return ino;
  }

  #notifyWatchers(eventType: string, changedPath: string): void {
    const norm = normalizePosix(changedPath);
    for (let i = 0; i < this.#watchers.length; i++) {
      const reg = this.#watchers[i]!;
      if (norm === reg.path) {
        reg.watcher.emit("change", eventType, basenamePosix(norm));
      } else if (reg.path === "/") {
        const rel = norm.slice(1);
        if (reg.recursive || !rel.includes("/")) {
          reg.watcher.emit("change", eventType, rel);
        }
      } else if (norm.startsWith(reg.path + "/")) {
        const rel = norm.slice(reg.path.length + 1);
        if (reg.recursive || !rel.includes("/")) {
          reg.watcher.emit("change", eventType, rel);
        }
      }
    }
    for (let i = 0; i < this.#statWatchers.length; i++) {
      const reg = this.#statWatchers[i]!;
      if (reg.path === norm) {
        let curr: VfsStats;
        try {
          curr = this.statSync(norm);
        } catch {
          curr = new VfsStats(0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        }
        const prev = reg.lastStats;
        reg.lastStats = curr;
        reg.listener(curr, prev);
      }
    }
  }

  #resolve(inputPath: string, followLast: boolean, syscall: string, depth: number = 0): ResolvedNode {
    if (depth > MAX_SYMLINK_DEPTH) {
      throw createELOOP(syscall, inputPath);
    }
    const norm = normalizePosix(inputPath);
    if (norm === "/") {
      return new ResolvedNode(this.#rootIno, 0, "", "/");
    }
    const parts = norm.slice(1).split("/");
    let curIno = this.#rootIno;
    let curPath = "";
    for (let i = 0; i < parts.length; i++) {
      const name = parts[i]!;
      const cur = this.#getInode(curIno);
      if (cur.kind !== KIND_DIR) {
        throw createENOTDIR(syscall, inputPath);
      }
      const nextIno = cur.children.get(name);
      if (nextIno === undefined) {
        throw createENOENT(syscall, inputPath);
      }
      const next = this.#getInode(nextIno);
      const isLast = i === parts.length - 1;
      if (next.kind === KIND_SYMLINK && (!isLast || followLast)) {
        const targetPath = next.target.startsWith("/")
          ? next.target
          : joinPosix(curPath === "" ? "/" : curPath, next.target);
        const rest = isLast ? "" : "/" + parts.slice(i + 1).join("/");
        return this.#resolve(targetPath + rest, followLast, syscall, depth + 1);
      }
      if (isLast) {
        return new ResolvedNode(nextIno, curIno, name, curPath + "/" + name);
      }
      curIno = nextIno;
      curPath = curPath + "/" + name;
    }
    return new ResolvedNode(this.#rootIno, 0, "", "/");
  }

  #resolveParent(inputPath: string, syscall: string): ParentEntry {
    const norm = normalizePosix(inputPath);
    if (norm === "/") {
      throw createEISDIR(syscall, inputPath);
    }
    const parentPath = dirnamePosix(norm);
    const name = basenamePosix(norm);
    const res = this.#resolve(parentPath, true, syscall);
    if (this.#getInode(res.ino).kind !== KIND_DIR) {
      throw createENOTDIR(syscall, inputPath);
    }
    return new ParentEntry(res.ino, name, norm);
  }

  override openSync(path: string, flags?: string | number, mode?: number): VfsFileHandleLike {
    const parsed = parseOpenFlags(flags);
    if ((parsed.write || parsed.create || parsed.trunc) && this.#readonly) {
      throw createEROFS("open", path);
    }
    const norm = normalizePosix(path);
    const perm = mode !== undefined ? (S_IFREG | (mode & 0o7777)) : DEFAULT_FILE_MODE;

    let ino = 0;
    let justCreated = false;
    try {
      const res = this.#resolve(norm, true, "open");
      ino = res.ino;
    } catch (err) {
      if (err instanceof VfsErrnoError && err.code === "ENOENT" && parsed.create) {
        const { parentIno, name } = this.#resolveParent(norm, "open");
        const createdIno = this.#newInode(KIND_FILE, perm);
        const parent = this.#getInode(parentIno);
        const created = this.#getInode(createdIno);
        parent.children.set(name, createdIno);
        parent.mtimeMs = created.mtimeMs;
        ino = createdIno;
        justCreated = true;
        this.#notifyWatchers("rename", norm);
      } else {
        throw err;
      }
    }

    if (parsed.excl && !justCreated) {
      throw createEEXIST("open", path);
    }
    const inode = this.#getInode(ino);
    if (inode.kind === KIND_DIR) {
      throw createEISDIR("open", path);
    }
    if (parsed.trunc && parsed.write) {
      inode.data = new Uint8Array(0);
      inode.mtimeMs = Date.now();
    }

    const notify = (ev: string, p: string): void => this.#notifyWatchers(ev, p);
    return new MemoryFileHandle(
      norm,
      parsed.str,
      inode.mode,
      inode,
      parsed.read,
      parsed.write,
      parsed.append,
      notify,
    );
  }

  override async open(path: string, flags?: string | number, mode?: number): Promise<VfsFileHandleLike> {
    return this.openSync(path, flags, mode);
  }

  override statSync(path: string, _options?: StatOptions): VfsStats {
    const res = this.#resolve(path, true, "stat");
    return inodeToStats(this.#getInode(res.ino));
  }

  override async stat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.statSync(path, options);
  }

  override lstatSync(path: string, _options?: StatOptions): VfsStats {
    const res = this.#resolve(path, false, "lstat");
    return inodeToStats(this.#getInode(res.ino));
  }

  override async lstat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.lstatSync(path, options);
  }

  override readdirSync(path: string, options?: ReaddirOptions | string): string[] | VfsDirent[] {
    const norm = normalizePosix(path);
    const res = this.#resolve(norm, true, "scandir");
    const rootDir = this.#getInode(res.ino);
    if (rootDir.kind !== KIND_DIR) {
      throw createENOTDIR("scandir", path);
    }
    const withFileTypes = typeof options === "object" && options !== null && options.withFileTypes === true;
    const recursive = typeof options === "object" && options !== null && options.recursive === true;

    if (withFileTypes) {
      const out: VfsDirent[] = [];
      const walk = (dirIno: number, dirPath: string): void => {
        const dir = this.#getInode(dirIno);
        for (const [name, childIno] of dir.children.entries()) {
          const child = this.#getInode(childIno);
          out.push(new VfsDirent(name, dirPath, child.mode));
          if (recursive && child.kind === KIND_DIR) {
            walk(childIno, dirPath === "/" ? "/" + name : dirPath + "/" + name);
          }
        }
      };
      walk(res.ino, norm);
      return out;
    }

    const names: string[] = [];
    const walkNames = (dirIno: number, prefix: string): void => {
      const dir = this.#getInode(dirIno);
      for (const [name, childIno] of dir.children.entries()) {
        const child = this.#getInode(childIno);
        const rel = prefix === "" ? name : prefix + "/" + name;
        names.push(rel);
        if (recursive && child.kind === KIND_DIR) {
          walkNames(childIno, rel);
        }
      }
    };
    walkNames(res.ino, "");
    return names;
  }

  override async readdir(path: string, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.readdirSync(path, options);
  }

  override mkdirSync(path: string, options?: MkdirOptions | number): string | undefined {
    if (this.#readonly) throw createEROFS("mkdir", path);
    const norm = normalizePosix(path);
    const recursive = typeof options === "object" && options !== null && options.recursive === true;
    const rawMode = typeof options === "number"
      ? options
      : (typeof options === "object" && options !== null && options.mode !== undefined ? options.mode : 0o755);
    const dirMode = S_IFDIR | (rawMode & 0o7777);

    if (norm === "/") {
      if (recursive) return undefined;
      throw createEEXIST("mkdir", path);
    }

    if (recursive) {
      const parts = norm.slice(1).split("/");
      let curIno = this.#rootIno;
      let curPath = "";
      let firstCreated: string | undefined = undefined;
      for (let i = 0; i < parts.length; i++) {
        const part = parts[i]!;
        curPath += "/" + part;
        const cur = this.#getInode(curIno);
        const existingIno = cur.children.get(part);
        if (existingIno !== undefined) {
          if (this.#getInode(existingIno).kind !== KIND_DIR) {
            throw createENOTDIR("mkdir", curPath);
          }
          curIno = existingIno;
        } else {
          const createdIno = this.#newInode(KIND_DIR, dirMode);
          const created = this.#getInode(createdIno);
          cur.children.set(part, createdIno);
          cur.mtimeMs = created.mtimeMs;
          cur.nlink++;
          if (firstCreated === undefined) firstCreated = curPath;
          this.#notifyWatchers("rename", curPath);
          curIno = createdIno;
        }
      }
      return firstCreated;
    }

    const { parentIno, name } = this.#resolveParent(norm, "mkdir");
    const parent = this.#getInode(parentIno);
    if (parent.children.has(name)) {
      throw createEEXIST("mkdir", path);
    }
    const createdIno = this.#newInode(KIND_DIR, dirMode);
    const created = this.#getInode(createdIno);
    parent.children.set(name, createdIno);
    parent.mtimeMs = created.mtimeMs;
    parent.nlink++;
    this.#notifyWatchers("rename", norm);
    return undefined;
  }

  override async mkdir(path: string, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.mkdirSync(path, options);
  }

  override rmdirSync(path: string): void {
    if (this.#readonly) throw createEROFS("rmdir", path);
    const norm = normalizePosix(path);
    if (norm === "/") throw createEINVAL("rmdir", path);
    const { parentIno, name } = this.#resolveParent(norm, "rmdir");
    const parent = this.#getInode(parentIno);
    const targetIno = parent.children.get(name);
    if (targetIno === undefined) throw createENOENT("rmdir", path);
    const target = this.#getInode(targetIno);
    if (target.kind !== KIND_DIR) throw createENOTDIR("rmdir", path);
    if (target.children.size > 0) throw createENOTEMPTY("rmdir", path);
    parent.children.delete(name);
    this.#inodes.delete(targetIno);
    parent.nlink = Math.max(2, parent.nlink - 1);
    parent.mtimeMs = Date.now();
    this.#notifyWatchers("rename", norm);
  }

  override async rmdir(path: string): Promise<void> {
    this.rmdirSync(path);
  }

  override unlinkSync(path: string): void {
    if (this.#readonly) throw createEROFS("unlink", path);
    const norm = normalizePosix(path);
    if (norm === "/") throw createEISDIR("unlink", path);
    const { parentIno, name } = this.#resolveParent(norm, "unlink");
    const parent = this.#getInode(parentIno);
    const targetIno = parent.children.get(name);
    if (targetIno === undefined) throw createENOENT("unlink", path);
    const target = this.#getInode(targetIno);
    if (target.kind === KIND_DIR) throw createEISDIR("unlink", path);
    parent.children.delete(name);
    target.nlink = Math.max(0, target.nlink - 1);
    if (target.nlink === 0) {
      this.#inodes.delete(targetIno);
    }
    parent.mtimeMs = Date.now();
    this.#notifyWatchers("rename", norm);
  }

  override async unlink(path: string): Promise<void> {
    this.unlinkSync(path);
  }

  override renameSync(oldPath: string, newPath: string): void {
    if (this.#readonly) throw createEROFS("rename", oldPath);
    const oldNorm = normalizePosix(oldPath);
    const newNorm = normalizePosix(newPath);
    if (oldNorm === newNorm) return;
    if (oldNorm === "/" || newNorm === "/") throw createEINVAL("rename", oldPath);
    const src = this.#resolveParent(oldNorm, "rename");
    const srcParent = this.#getInode(src.parentIno);
    const targetIno = srcParent.children.get(src.name);
    if (targetIno === undefined) throw createENOENT("rename", oldPath);
    const target = this.#getInode(targetIno);
    const dst = this.#resolveParent(newNorm, "rename");
    const dstParent = this.#getInode(dst.parentIno);
    const existingIno = dstParent.children.get(dst.name);
    if (existingIno !== undefined) {
      const existing = this.#getInode(existingIno);
      if (existing.kind === KIND_DIR && target.kind !== KIND_DIR) {
        throw createEISDIR("rename", newPath);
      }
      if (existing.kind !== KIND_DIR && target.kind === KIND_DIR) {
        throw createENOTDIR("rename", newPath);
      }
      if (existing.kind === KIND_DIR && existing.children.size > 0) {
        throw createENOTEMPTY("rename", newPath);
      }
      if (existingIno !== targetIno) {
        existing.nlink = Math.max(0, existing.nlink - 1);
        if (existing.nlink === 0) this.#inodes.delete(existingIno);
      }
    }
    srcParent.children.delete(src.name);
    dstParent.children.set(dst.name, targetIno);
    const now = Date.now();
    srcParent.mtimeMs = now;
    dstParent.mtimeMs = now;
    target.ctimeMs = now;
    this.#notifyWatchers("rename", oldNorm);
    this.#notifyWatchers("rename", newNorm);
  }

  override async rename(oldPath: string, newPath: string): Promise<void> {
    this.renameSync(oldPath, newPath);
  }

  override linkSync(existingPath: string, newPath: string): void {
    if (this.#readonly) throw createEROFS("link", newPath);
    const existingRes = this.#resolve(existingPath, true, "link");
    const existingInode = this.#getInode(existingRes.ino);
    if (existingInode.kind === KIND_DIR) {
      throw createEISDIR("link", existingPath);
    }
    const { parentIno, name, fullPath } = this.#resolveParent(newPath, "link");
    const parent = this.#getInode(parentIno);
    if (parent.children.has(name)) {
      throw createEEXIST("link", newPath);
    }
    parent.children.set(name, existingRes.ino);
    existingInode.nlink++;
    existingInode.ctimeMs = Date.now();
    parent.mtimeMs = existingInode.ctimeMs;
    this.#notifyWatchers("rename", fullPath);
  }

  override async link(existingPath: string, newPath: string): Promise<void> {
    this.linkSync(existingPath, newPath);
  }

  override readlinkSync(path: string, _options?: EncodingOptions | string): string {
    const res = this.#resolve(path, false, "readlink");
    const inode = this.#getInode(res.ino);
    if (inode.kind !== KIND_SYMLINK) {
      throw createEINVAL("readlink", path);
    }
    return inode.target;
  }

  override async readlink(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.readlinkSync(path, options);
  }

  override symlinkSync(target: string, path: string, _type?: string): void {
    if (this.#readonly) throw createEROFS("symlink", path);
    const { parentIno, name, fullPath } = this.#resolveParent(path, "symlink");
    const parent = this.#getInode(parentIno);
    if (parent.children.has(name)) {
      throw createEEXIST("symlink", path);
    }
    const linkIno = this.#newInode(KIND_SYMLINK, DEFAULT_SYMLINK_MODE, target);
    const link = this.#getInode(linkIno);
    parent.children.set(name, linkIno);
    parent.mtimeMs = link.mtimeMs;
    this.#notifyWatchers("rename", fullPath);
  }

  override async symlink(target: string, path: string, type?: string): Promise<void> {
    this.symlinkSync(target, path, type);
  }

  override realpathSync(path: string, _options?: EncodingOptions | string): string {
    const res = this.#resolve(path, true, "realpath");
    return res.resolvedPath;
  }

  override async realpath(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.realpathSync(path, options);
  }

  chmodSync(path: string, mode: number): void {
    if (this.#readonly) throw createEROFS("chmod", path);
    const res = this.#resolve(path, true, "chmod");
    const inode = this.#getInode(res.ino);
    inode.mode = (inode.mode & S_IFMT) | (mode & 0o7777);
    inode.ctimeMs = Date.now();
  }

  lchmodSync(path: string, mode: number): void {
    if (this.#readonly) throw createEROFS("lchmod", path);
    const res = this.#resolve(path, false, "lchmod");
    const inode = this.#getInode(res.ino);
    inode.mode = (inode.mode & S_IFMT) | (mode & 0o7777);
    inode.ctimeMs = Date.now();
  }

  chownSync(path: string, uid: number, gid: number): void {
    if (this.#readonly) throw createEROFS("chown", path);
    const res = this.#resolve(path, true, "chown");
    const inode = this.#getInode(res.ino);
    inode.uid = uid;
    inode.gid = gid;
    inode.ctimeMs = Date.now();
  }

  override lchownSync(path: string, uid: number, gid: number): void {
    if (this.#readonly) throw createEROFS("lchown", path);
    const res = this.#resolve(path, false, "lchown");
    const inode = this.#getInode(res.ino);
    inode.uid = uid;
    inode.gid = gid;
    inode.ctimeMs = Date.now();
  }

  utimesSync(path: string, atime: number | Date, mtime: number | Date): void {
    if (this.#readonly) throw createEROFS("utimes", path);
    const res = this.#resolve(path, true, "utimes");
    const inode = this.#getInode(res.ino);
    inode.atimeMs = toTimestampMs(atime);
    inode.mtimeMs = toTimestampMs(mtime);
    inode.ctimeMs = Date.now();
  }

  lutimesSync(path: string, atime: number | Date, mtime: number | Date): void {
    if (this.#readonly) throw createEROFS("lutimes", path);
    const res = this.#resolve(path, false, "lutimes");
    const inode = this.#getInode(res.ino);
    inode.atimeMs = toTimestampMs(atime);
    inode.mtimeMs = toTimestampMs(mtime);
    inode.ctimeMs = Date.now();
  }

  override watch(path: string, options?: WatchOptions): VfsWatcher {
    const norm = normalizePosix(path);
    this.#resolve(norm, true, "watch");
    const recursive = options !== undefined && options.recursive === true;
    const reg: WatcherReg = {
      path: norm,
      recursive,
      watcher: null as unknown as VfsWatcher,
    };
    const watcher = new VfsWatcher(() => {
      const idx = this.#watchers.indexOf(reg);
      if (idx !== -1) this.#watchers.splice(idx, 1);
    });
    reg.watcher = watcher;
    this.#watchers.push(reg);
    return watcher;
  }

  override async *watchAsync(path: string, options?: WatchOptions): AsyncGenerator<VfsWatchEvent, void, unknown> {
    const watcher = this.watch(path, options);
    const queue: VfsWatchEvent[] = [];
    let wake: (() => void) | null = null;
    let done = false;

    watcher.on("change", (eventType: string, filename: string | null) => {
      queue.push({ eventType, filename });
      if (wake !== null) {
        const fn = wake;
        wake = null;
        fn();
      }
    });
    watcher.on("close", () => {
      done = true;
      if (wake !== null) {
        const fn = wake;
        wake = null;
        fn();
      }
    });

    try {
      while (!done || queue.length > 0) {
        if (queue.length > 0) {
          yield queue.shift()!;
        } else {
          await new Promise<void>((resolve) => {
            wake = resolve;
          });
        }
      }
    } finally {
      watcher.close();
    }
  }

  override watchFile(path: string, _options?: WatchFileOptions, listener?: StatWatchListener): void {
    if (!listener) return;
    const norm = normalizePosix(path);
    let initial: VfsStats;
    try {
      initial = this.statSync(norm);
    } catch {
      initial = new VfsStats(0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
    }
    this.#statWatchers.push({ path: norm, listener, lastStats: initial });
  }

  override unwatchFile(path: string, listener?: StatWatchListener): void {
    const norm = normalizePosix(path);
    for (let i = this.#statWatchers.length - 1; i >= 0; i--) {
      const reg = this.#statWatchers[i]!;
      if (reg.path === norm && (listener === undefined || reg.listener === listener)) {
        this.#statWatchers.splice(i, 1);
      }
    }
  }
}

// ============================================================================
// RealFSProvider (33 prototype members)
// ============================================================================

class RealFileHandle implements VfsFileHandleLike {
  readonly path: string;
  readonly flags: string;
  readonly mode: number;
  position = 0;
  #fd: number;
  #closed = false;

  constructor(path: string, flags: string, mode: number, realFd: number) {
    this.path = path;
    this.flags = flags;
    this.mode = mode;
    this.#fd = realFd;
  }

  get closed(): boolean {
    return this.#closed;
  }

  readSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number {
    if (this.#closed) throw createEBADF("read");
    const pos = position !== null && position >= 0 ? position : this.position;
    const n = fs.readSync(this.#fd, buffer, offset, length, pos);
    if (position === null || position < 0) {
      this.position = pos + n;
    }
    return n;
  }

  async read(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesRead: number; buffer: Uint8Array }> {
    const bytesRead = this.readSync(buffer, offset, length, position);
    return { bytesRead, buffer };
  }

  writeSync(buffer: Uint8Array, offset: number, length: number, position: number | null): number {
    if (this.#closed) throw createEBADF("write");
    const pos = position !== null && position >= 0 ? position : this.position;
    const n = fs.writeSync(this.#fd, buffer, offset, length, pos);
    if (position === null || position < 0) {
      this.position = pos + n;
    }
    return n;
  }

  async write(buffer: Uint8Array, offset: number, length: number, position: number | null): Promise<{ bytesWritten: number; buffer: Uint8Array }> {
    const bytesWritten = this.writeSync(buffer, offset, length, position);
    return { bytesWritten, buffer };
  }

  readFileSync(encoding?: EncodingOption): Buffer | string {
    if (this.#closed) throw createEBADF("read");
    const st = fs.fstatSync(this.#fd);
    const buf = Buffer.alloc(st.size);
    let off = 0;
    while (off < st.size) {
      const n = fs.readSync(this.#fd, buf, off, st.size - off, off);
      if (n <= 0) break;
      off += n;
    }
    return decodeBuffer(buf.subarray(0, off), encoding);
  }

  async readFile(encoding?: EncodingOption): Promise<Buffer | string> {
    return this.readFileSync(encoding);
  }

  writeFileSync(data: FileData, encoding?: EncodingOption): void {
    if (this.#closed) throw createEBADF("write");
    const bytes = toBytes(data, encoding);
    fs.writeSync(this.#fd, bytes, 0, bytes.byteLength, 0);
    this.position = bytes.byteLength;
  }

  async writeFile(data: FileData, encoding?: EncodingOption): Promise<void> {
    this.writeFileSync(data, encoding);
  }

  statSync(_options?: StatOptions): VfsStats {
    if (this.#closed) throw createEBADF("fstat");
    return statsFromReal(fs.fstatSync(this.#fd));
  }

  async stat(options?: StatOptions): Promise<VfsStats> {
    return this.statSync(options);
  }

  truncateSync(len: number = 0): void {
    if (this.#closed) throw createEBADF("ftruncate");
    fs.ftruncateSync(this.#fd, len);
  }

  async truncate(len?: number): Promise<void> {
    this.truncateSync(len);
  }

  closeSync(): void {
    if (this.#closed) return;
    this.#closed = true;
    fs.closeSync(this.#fd);
  }

  async close(): Promise<void> {
    this.closeSync();
  }

  [Symbol.dispose](): void {
    this.closeSync();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    this.closeSync();
  }
}

export class RealFSProvider extends VirtualProvider {
  #rootPath: string;

  constructor(rootPath: string) {
    super();
    if (typeof rootPath !== "string") {
      throw invalidArgType("rootPath", "string", rootPath);
    }
    this.#rootPath = normalizePosix(rootPath);
  }

  get rootPath(): string {
    return this.#rootPath;
  }

  override get supportsWatch(): boolean {
    return true;
  }

  #toRealPath(vfsPath: string): string {
    const norm = normalizePosix(vfsPath);
    if (norm === "/") return this.#rootPath;
    if (this.#rootPath === "/") return norm;
    return this.#rootPath + norm;
  }

  override openSync(vfsPath: string, flags?: string | number, mode?: number): VfsFileHandleLike {
    const real = this.#toRealPath(vfsPath);
    const flagStr = typeof flags === "string" ? flags : "r";
    const perm = mode ?? 0o666;
    const realFd = fs.openSync(real, flagStr, perm);
    return new RealFileHandle(normalizePosix(vfsPath), flagStr, perm, realFd);
  }

  override async open(vfsPath: string, flags?: string | number, mode?: number): Promise<VfsFileHandleLike> {
    return this.openSync(vfsPath, flags, mode);
  }

  override statSync(vfsPath: string, _options?: StatOptions): VfsStats {
    return statsFromReal(fs.statSync(this.#toRealPath(vfsPath)));
  }

  override async stat(vfsPath: string, options?: StatOptions): Promise<VfsStats> {
    return this.statSync(vfsPath, options);
  }

  override lstatSync(vfsPath: string, _options?: StatOptions): VfsStats {
    return statsFromReal(fs.lstatSync(this.#toRealPath(vfsPath)));
  }

  override async lstat(vfsPath: string, options?: StatOptions): Promise<VfsStats> {
    return this.lstatSync(vfsPath, options);
  }

  override readdirSync(vfsPath: string, options?: ReaddirOptions | string): string[] | VfsDirent[] {
    const real = this.#toRealPath(vfsPath);
    const norm = normalizePosix(vfsPath);
    const withFileTypes = typeof options === "object" && options !== null && options.withFileTypes === true;
    const names = fs.readdirSync(real) as string[];
    if (!withFileTypes) return names;
    const out: VfsDirent[] = [];
    for (let i = 0; i < names.length; i++) {
      const name = names[i]!;
      let mode = DEFAULT_FILE_MODE;
      try {
        mode = fs.lstatSync(real === "/" ? "/" + name : real + "/" + name).mode;
      } catch { /* ignore */ }
      out.push(new VfsDirent(name, norm, mode));
    }
    return out;
  }

  override async readdir(vfsPath: string, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.readdirSync(vfsPath, options);
  }

  override mkdirSync(vfsPath: string, options?: MkdirOptions | number): string | undefined {
    const real = this.#toRealPath(vfsPath);
    if (typeof options === "object" && options !== null && options.recursive) {
      fs.mkdirSync(real, { recursive: true });
      return normalizePosix(vfsPath);
    }
    fs.mkdirSync(real);
    return undefined;
  }

  override async mkdir(vfsPath: string, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.mkdirSync(vfsPath, options);
  }

  override rmdirSync(vfsPath: string): void {
    fs.rmdirSync(this.#toRealPath(vfsPath));
  }

  override async rmdir(vfsPath: string): Promise<void> {
    this.rmdirSync(vfsPath);
  }

  override unlinkSync(vfsPath: string): void {
    fs.unlinkSync(this.#toRealPath(vfsPath));
  }

  override async unlink(vfsPath: string): Promise<void> {
    this.unlinkSync(vfsPath);
  }

  override renameSync(oldVfsPath: string, newVfsPath: string): void {
    fs.renameSync(this.#toRealPath(oldVfsPath), this.#toRealPath(newVfsPath));
  }

  override async rename(oldVfsPath: string, newVfsPath: string): Promise<void> {
    this.renameSync(oldVfsPath, newVfsPath);
  }

  override readlinkSync(vfsPath: string, _options?: EncodingOptions | string): string {
    return fs.readlinkSync(this.#toRealPath(vfsPath));
  }

  override async readlink(vfsPath: string, options?: EncodingOptions | string): Promise<string> {
    return this.readlinkSync(vfsPath, options);
  }

  override symlinkSync(target: string, vfsPath: string, _type?: string): void {
    fs.symlinkSync(target, this.#toRealPath(vfsPath));
  }

  override async symlink(target: string, vfsPath: string, type?: string): Promise<void> {
    this.symlinkSync(target, vfsPath, type);
  }

  override realpathSync(vfsPath: string, _options?: EncodingOptions | string): string {
    const real = fs.realpathSync(this.#toRealPath(vfsPath));
    if (real === this.#rootPath) return "/";
    if (real.startsWith(this.#rootPath + "/")) {
      return real.slice(this.#rootPath.length);
    }
    return normalizePosix(vfsPath);
  }

  override async realpath(vfsPath: string, options?: EncodingOptions | string): Promise<string> {
    return this.realpathSync(vfsPath, options);
  }

  override accessSync(vfsPath: string, mode?: number): void {
    fs.accessSync(this.#toRealPath(vfsPath), mode);
  }

  override async access(vfsPath: string, mode?: number): Promise<void> {
    this.accessSync(vfsPath, mode);
  }

  lchmodSync(vfsPath: string, mode: number): void {
    fs.chmodSync(this.#toRealPath(vfsPath), mode);
  }

  override copyFileSync(srcVfsPath: string, destVfsPath: string, mode?: number): void {
    fs.copyFileSync(this.#toRealPath(srcVfsPath), this.#toRealPath(destVfsPath), mode);
  }

  override async copyFile(srcVfsPath: string, destVfsPath: string, mode?: number): Promise<void> {
    this.copyFileSync(srcVfsPath, destVfsPath, mode);
  }

  override watch(vfsPath: string, _options?: WatchOptions): VfsWatcher {
    const real = this.#toRealPath(vfsPath);
    const nativeWatcher = fs.watch(real);
    const watcher = new VfsWatcher(() => {
      nativeWatcher.close();
    });
    return watcher;
  }

  override async *watchAsync(vfsPath: string, options?: WatchOptions): AsyncGenerator<VfsWatchEvent, void, unknown> {
    const watcher = this.watch(vfsPath, options);
    watcher.close();
  }

  override watchFile(vfsPath: string, _options?: WatchFileOptions, listener?: StatWatchListener): void {
    const real = this.#toRealPath(vfsPath);
    if (listener) {
      fs.watchFile(real, (curr, prev) => {
        listener(statsFromReal(curr), statsFromReal(prev));
      });
    }
  }

  override unwatchFile(vfsPath: string, _listener?: StatWatchListener): void {
    fs.unwatchFile(this.#toRealPath(vfsPath));
  }
}

// ============================================================================
// ComposableProvider (42 prototype members)
// ============================================================================

export class ComposableProvider extends VirtualProvider {
  #providers: VirtualProvider[];
  #whiteouts = new Set<string>();

  constructor(providers: VirtualProvider[]) {
    super();
    if (!Array.isArray(providers)) {
      throw invalidArgType("providers", "Array", providers);
    }
    if (providers.length === 0) {
      throw outOfRange("providers.length", ">= 1", 0);
    }
    for (let i = 0; i < providers.length; i++) {
      if (!(providers[i] instanceof VirtualProvider)) {
        throw invalidArgType(`providers[${i}]`, "VirtualProvider", providers[i]);
      }
    }
    this.#providers = providers.slice();
  }

  get providers(): VirtualProvider[] {
    return this.#providers.slice();
  }

  override get readonly(): boolean {
    return this.#providers[0]!.readonly;
  }

  override get supportsSymlinks(): boolean {
    return this.#providers[0]!.supportsSymlinks;
  }

  override get supportsWatch(): boolean {
    return this.#providers[0]!.supportsWatch;
  }

  #isWhiteout(path: string): boolean {
    let cur = normalizePosix(path);
    while (cur !== "/") {
      if (this.#whiteouts.has(cur)) return true;
      cur = dirnamePosix(cur);
    }
    return false;
  }

  #clearWhiteout(path: string): void {
    let cur = normalizePosix(path);
    while (cur !== "/") {
      this.#whiteouts.delete(cur);
      cur = dirnamePosix(cur);
    }
  }

  #ensureTopDirs(dirPath: string): void {
    const norm = normalizePosix(dirPath);
    if (norm === "/") return;
    const top = this.#providers[0]!;
    if (!top.existsSync(norm)) {
      top.mkdirSync(norm, { recursive: true });
    }
  }

  #copyUp(path: string): void {
    const norm = normalizePosix(path);
    const top = this.#providers[0]!;
    if (top.existsSync(norm)) return;
    for (let i = 1; i < this.#providers.length; i++) {
      const layer = this.#providers[i]!;
      if (layer.existsSync(norm)) {
        const st = layer.lstatSync(norm);
        this.#ensureTopDirs(dirnamePosix(norm));
        if (st.isDirectory()) {
          top.mkdirSync(norm, { recursive: true });
        } else if (st.isSymbolicLink() && top.supportsSymlinks) {
          top.symlinkSync(layer.readlinkSync(norm), norm);
        } else {
          const data = layer.readFileSync(norm);
          top.writeFileSync(norm, data);
        }
        return;
      }
    }
  }

  #findLayer(path: string): VirtualProvider | null {
    const norm = normalizePosix(path);
    if (this.#isWhiteout(norm)) return null;
    for (let i = 0; i < this.#providers.length; i++) {
      const layer = this.#providers[i]!;
      try {
        layer.lstatSync(norm);
        return layer;
      } catch {
        // continue
      }
    }
    return null;
  }

  override openSync(path: string, flags: string | number = "r", mode?: number): VfsFileHandleLike {
    const norm = normalizePosix(path);
    const parsed = parseOpenFlags(flags);
    const top = this.#providers[0]!;

    if (parsed.write || parsed.create || parsed.trunc) {
      if (this.readonly) throw createEROFS("open", path);
      if (!this.#isWhiteout(norm) && !top.existsSync(norm)) {
        this.#copyUp(norm);
      }
      this.#ensureTopDirs(dirnamePosix(norm));
      this.#clearWhiteout(norm);
      return top.openSync(norm, flags, mode);
    }

    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("open", path);
    return layer.openSync(norm, flags, mode);
  }

  override async open(path: string, flags: string | number = "r", mode?: number): Promise<VfsFileHandleLike> {
    return this.openSync(path, flags, mode);
  }

  override statSync(path: string, options?: StatOptions): VfsStats {
    const norm = normalizePosix(path);
    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("stat", path);
    return layer.statSync(norm, options);
  }

  override async stat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.statSync(path, options);
  }

  override lstatSync(path: string, options?: StatOptions): VfsStats {
    const norm = normalizePosix(path);
    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("lstat", path);
    return layer.lstatSync(norm, options);
  }

  override async lstat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.lstatSync(path, options);
  }

  override readdirSync(path: string, options?: ReaddirOptions | string): string[] | VfsDirent[] {
    const norm = normalizePosix(path);
    if (this.#isWhiteout(norm)) throw createENOENT("scandir", path);
    const withFileTypes = typeof options === "object" && options !== null && options.withFileTypes === true;
    let foundDir = false;
    const seen = new Set<string>();
    const names: string[] = [];
    const dirents: VfsDirent[] = [];

    for (let i = 0; i < this.#providers.length; i++) {
      const layer = this.#providers[i]!;
      let entries: VfsDirent[];
      try {
        entries = layer.readdirSync(norm, { withFileTypes: true }) as VfsDirent[];
        foundDir = true;
      } catch {
        continue;
      }
      for (let j = 0; j < entries.length; j++) {
        const ent = entries[j]!;
        if (seen.has(ent.name)) continue;
        const childPath = norm === "/" ? "/" + ent.name : norm + "/" + ent.name;
        if (this.#isWhiteout(childPath)) continue;
        seen.add(ent.name);
        if (withFileTypes) {
          dirents.push(ent);
        } else {
          names.push(ent.name);
        }
      }
    }

    if (!foundDir) throw createENOENT("scandir", path);
    return withFileTypes ? dirents : names;
  }

  override async readdir(path: string, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.readdirSync(path, options);
  }

  override mkdirSync(path: string, options?: MkdirOptions | number): string | undefined {
    if (this.readonly) throw createEROFS("mkdir", path);
    const norm = normalizePosix(path);
    this.#clearWhiteout(norm);
    this.#ensureTopDirs(dirnamePosix(norm));
    return this.#providers[0]!.mkdirSync(norm, options);
  }

  override async mkdir(path: string, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.mkdirSync(path, options);
  }

  override unlinkSync(path: string): void {
    if (this.readonly) throw createEROFS("unlink", path);
    const norm = normalizePosix(path);
    if (this.#findLayer(norm) === null) throw createENOENT("unlink", path);
    const top = this.#providers[0]!;
    if (top.existsSync(norm)) {
      top.unlinkSync(norm);
    }
    this.#whiteouts.add(norm);
  }

  override async unlink(path: string): Promise<void> {
    this.unlinkSync(path);
  }

  override rmdirSync(path: string): void {
    if (this.readonly) throw createEROFS("rmdir", path);
    const norm = normalizePosix(path);
    const entries = this.readdirSync(norm);
    if (entries.length > 0) throw createENOTEMPTY("rmdir", path);
    const top = this.#providers[0]!;
    if (top.existsSync(norm)) {
      top.rmdirSync(norm);
    }
    this.#whiteouts.add(norm);
  }

  override async rmdir(path: string): Promise<void> {
    this.rmdirSync(path);
  }

  override renameSync(oldPath: string, newPath: string): void {
    if (this.readonly) throw createEROFS("rename", oldPath);
    const oldNorm = normalizePosix(oldPath);
    const newNorm = normalizePosix(newPath);
    this.#copyUp(oldNorm);
    this.#ensureTopDirs(dirnamePosix(newNorm));
    this.#clearWhiteout(newNorm);
    this.#providers[0]!.renameSync(oldNorm, newNorm);
    this.#whiteouts.add(oldNorm);
  }

  override async rename(oldPath: string, newPath: string): Promise<void> {
    this.renameSync(oldPath, newPath);
  }

  override copyFileSync(src: string, dest: string, mode?: number): void {
    if (this.readonly) throw createEROFS("copyfile", dest);
    const data = this.readFileSync(src);
    const destNorm = normalizePosix(dest);
    this.#ensureTopDirs(dirnamePosix(destNorm));
    this.#clearWhiteout(destNorm);
    this.#providers[0]!.writeFileSync(destNorm, data, mode !== undefined ? { mode } : undefined);
  }

  override async copyFile(src: string, dest: string, mode?: number): Promise<void> {
    this.copyFileSync(src, dest, mode);
  }

  override linkSync(existingPath: string, newPath: string): void {
    if (this.readonly) throw createEROFS("link", newPath);
    const oldNorm = normalizePosix(existingPath);
    const newNorm = normalizePosix(newPath);
    this.#copyUp(oldNorm);
    this.#ensureTopDirs(dirnamePosix(newNorm));
    this.#clearWhiteout(newNorm);
    this.#providers[0]!.linkSync(oldNorm, newNorm);
  }

  override async link(existingPath: string, newPath: string): Promise<void> {
    this.linkSync(existingPath, newPath);
  }

  override symlinkSync(target: string, path: string, type?: string): void {
    if (this.readonly) throw createEROFS("symlink", path);
    const norm = normalizePosix(path);
    this.#ensureTopDirs(dirnamePosix(norm));
    this.#clearWhiteout(norm);
    this.#providers[0]!.symlinkSync(target, norm, type);
  }

  override async symlink(target: string, path: string, type?: string): Promise<void> {
    this.symlinkSync(target, path, type);
  }

  override readlinkSync(path: string, options?: EncodingOptions | string): string {
    const norm = normalizePosix(path);
    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("readlink", path);
    return layer.readlinkSync(norm, options);
  }

  override async readlink(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.readlinkSync(path, options);
  }

  override realpathSync(path: string, options?: EncodingOptions | string): string {
    const norm = normalizePosix(path);
    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("realpath", path);
    return layer.realpathSync(norm, options);
  }

  override async realpath(path: string, options?: EncodingOptions | string): Promise<string> {
    return this.realpathSync(path, options);
  }

  override accessSync(path: string, mode?: number): void {
    const norm = normalizePosix(path);
    const layer = this.#findLayer(norm);
    if (layer === null) throw createENOENT("access", path);
    layer.accessSync(norm, mode);
  }

  override async access(path: string, mode?: number): Promise<void> {
    this.accessSync(path, mode);
  }

  chmodSync(path: string, mode: number): void {
    if (this.readonly) throw createEROFS("chmod", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    const top = this.#providers[0]!;
    if (top instanceof MemoryProvider || top instanceof ComposableProvider) {
      top.chmodSync(norm, mode);
    }
  }

  lchmodSync(path: string, mode: number): void {
    if (this.readonly) throw createEROFS("lchmod", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    const top = this.#providers[0]!;
    if (top instanceof MemoryProvider || top instanceof ComposableProvider || top instanceof RealFSProvider) {
      top.lchmodSync(norm, mode);
    }
  }

  chownSync(path: string, uid: number, gid: number): void {
    if (this.readonly) throw createEROFS("chown", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    const top = this.#providers[0]!;
    if (top instanceof MemoryProvider || top instanceof ComposableProvider) {
      top.chownSync(norm, uid, gid);
    }
  }

  override lchownSync(path: string, uid: number, gid: number): void {
    if (this.readonly) throw createEROFS("lchown", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    this.#providers[0]!.lchownSync(norm, uid, gid);
  }

  utimesSync(path: string, atime: number | Date, mtime: number | Date): void {
    if (this.readonly) throw createEROFS("utimes", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    const top = this.#providers[0]!;
    if (top instanceof MemoryProvider || top instanceof ComposableProvider) {
      top.utimesSync(norm, atime, mtime);
    }
  }

  lutimesSync(path: string, atime: number | Date, mtime: number | Date): void {
    if (this.readonly) throw createEROFS("lutimes", path);
    const norm = normalizePosix(path);
    this.#copyUp(norm);
    const top = this.#providers[0]!;
    if (top instanceof MemoryProvider || top instanceof ComposableProvider) {
      top.lutimesSync(norm, atime, mtime);
    }
  }

  override watch(path: string, options?: WatchOptions): VfsWatcher {
    return this.#providers[0]!.watch(path, options);
  }

  override watchAsync(path: string, options?: WatchOptions): AsyncGenerator<VfsWatchEvent, void, unknown> {
    return this.#providers[0]!.watchAsync(path, options);
  }

  override watchFile(path: string, options?: WatchFileOptions, listener?: StatWatchListener): void {
    this.#providers[0]!.watchFile(path, options, listener);
  }

  override unwatchFile(path: string, listener?: StatWatchListener): void {
    this.#providers[0]!.unwatchFile(path, listener);
  }
}

// ============================================================================
// ZipProvider (19 prototype members)
// ============================================================================

export interface ZipEntryLike {
  name: string;
  size?: number | undefined;
  isDirectory?: boolean | undefined;
  data?: Uint8Array | undefined;
  readSync?: (() => Uint8Array) | undefined;
}

export interface ZipSourceLike {
  writable?: boolean | undefined;
  has(name: string): boolean;
  getSync?(name: string): ZipEntryLike | null;
  get(name: string): ZipEntryLike | null | Promise<ZipEntryLike | null>;
  deleteSync?(name: string): boolean;
  delete?(name: string): boolean | Promise<boolean>;
  entries?(): Iterable<ZipEntryLike>;
  closeSync?(): void;
  close?(): void | Promise<void>;
}

function readU16LE(buf: Uint8Array, off: number): number {
  return buf[off]! | (buf[off + 1]! << 8);
}

function readU32LE(buf: Uint8Array, off: number): number {
  return (
    (buf[off]! |
      (buf[off + 1]! << 8) |
      (buf[off + 2]! << 16) |
      (buf[off + 3]! << 24)) >>> 0
  );
}

function parseZipToMemory(bytes: Uint8Array): MemoryProvider {
  const mem = new MemoryProvider();
  // Locate End of Central Directory (signature 0x06054b50)
  let eocd = -1;
  const minPos = Math.max(0, bytes.byteLength - 65557);
  for (let i = bytes.byteLength - 22; i >= minPos; i--) {
    if (readU32LE(bytes, i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd === -1) {
    mem.setReadOnly();
    return mem;
  }
  const cdSize = readU32LE(bytes, eocd + 12);
  const cdOff = readU32LE(bytes, eocd + 16);
  let pos = cdOff;
  const cdEnd = cdOff + cdSize;
  while (pos + 46 <= cdEnd && pos + 46 <= bytes.byteLength) {
    if (readU32LE(bytes, pos) !== 0x02014b50) break;
    const method = readU16LE(bytes, pos + 10);
    const compSize = readU32LE(bytes, pos + 20);
    const nameLen = readU16LE(bytes, pos + 28);
    const extraLen = readU16LE(bytes, pos + 30);
    const commentLen = readU16LE(bytes, pos + 32);
    const localHeaderOff = readU32LE(bytes, pos + 42);
    const nameBytes = bytes.subarray(pos + 46, pos + 46 + nameLen);
    const entryName = textDecoder.decode(nameBytes);
    pos += 46 + nameLen + extraLen + commentLen;

    const vfsPath = normalizePosix("/" + entryName);
    if (entryName.endsWith("/")) {
      mem.mkdirSync(vfsPath, { recursive: true });
    } else if (method === 0 && localHeaderOff + 30 <= bytes.byteLength && readU32LE(bytes, localHeaderOff) === 0x04034b50) {
      const lNameLen = readU16LE(bytes, localHeaderOff + 26);
      const lExtraLen = readU16LE(bytes, localHeaderOff + 28);
      const dataStart = localHeaderOff + 30 + lNameLen + lExtraLen;
      const parent = dirnamePosix(vfsPath);
      if (parent !== "/") mem.mkdirSync(parent, { recursive: true });
      mem.writeFileSync(vfsPath, bytes.subarray(dataStart, dataStart + compSize));
    }
  }
  mem.setReadOnly();
  return mem;
}

export class ZipProvider extends VirtualProvider {
  #source: ZipSourceLike | null;
  #mem: MemoryProvider;
  #readonly: boolean;
  #closed = false;

  constructor(source?: ZipSourceLike | Uint8Array) {
    super();
    if (source instanceof Uint8Array) {
      this.#source = null;
      this.#mem = parseZipToMemory(source);
      this.#readonly = true;
    } else if (source !== undefined && source !== null && typeof source === "object") {
      this.#source = source;
      this.#readonly = source.writable !== true;
      this.#mem = new MemoryProvider();
      if (typeof source.entries === "function") {
        for (const entry of source.entries()) {
          const p = normalizePosix("/" + entry.name);
          if (entry.isDirectory || entry.name.endsWith("/")) {
            this.#mem.mkdirSync(p, { recursive: true });
          } else {
            const parent = dirnamePosix(p);
            if (parent !== "/") this.#mem.mkdirSync(parent, { recursive: true });
            const raw = entry.data ?? (typeof entry.readSync === "function" ? entry.readSync() : new Uint8Array(0));
            this.#mem.writeFileSync(p, raw);
          }
        }
      }
      if (this.#readonly) {
        this.#mem.setReadOnly();
      }
    } else {
      this.#source = null;
      this.#mem = new MemoryProvider();
      this.#mem.setReadOnly();
      this.#readonly = true;
    }
  }

  override get readonly(): boolean {
    return this.#readonly;
  }

  #ensureOpen(syscall: string): void {
    if (this.#closed) throw createEBADF(syscall);
  }

  override openSync(path: string, flags?: string | number, mode?: number): VfsFileHandleLike {
    this.#ensureOpen("open");
    return this.#mem.openSync(path, flags, mode);
  }

  override async open(path: string, flags?: string | number, mode?: number): Promise<VfsFileHandleLike> {
    return this.openSync(path, flags, mode);
  }

  override statSync(path: string, options?: StatOptions): VfsStats {
    this.#ensureOpen("stat");
    return this.#mem.statSync(path, options);
  }

  override async stat(path: string, options?: StatOptions): Promise<VfsStats> {
    return this.statSync(path, options);
  }

  override readdirSync(path: string, options?: ReaddirOptions | string): string[] | VfsDirent[] {
    this.#ensureOpen("scandir");
    return this.#mem.readdirSync(path, options);
  }

  override async readdir(path: string, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.readdirSync(path, options);
  }

  override mkdirSync(path: string, options?: MkdirOptions | number): string | undefined {
    this.#ensureOpen("mkdir");
    if (this.#readonly) throw createEROFS("mkdir", path);
    return this.#mem.mkdirSync(path, options);
  }

  override async mkdir(path: string, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.mkdirSync(path, options);
  }

  override rmdirSync(path: string): void {
    this.#ensureOpen("rmdir");
    if (this.#readonly) throw createEROFS("rmdir", path);
    this.#mem.rmdirSync(path);
  }

  override async rmdir(path: string): Promise<void> {
    this.rmdirSync(path);
  }

  override unlinkSync(path: string): void {
    this.#ensureOpen("unlink");
    if (this.#readonly) throw createEROFS("unlink", path);
    this.#mem.unlinkSync(path);
  }

  override async unlink(path: string): Promise<void> {
    this.unlinkSync(path);
  }

  override renameSync(oldPath: string, newPath: string): void {
    this.#ensureOpen("rename");
    if (this.#readonly) throw createEROFS("rename", oldPath);
    this.#mem.renameSync(oldPath, newPath);
  }

  override async rename(oldPath: string, newPath: string): Promise<void> {
    this.renameSync(oldPath, newPath);
  }

  closeSync(): void {
    if (this.#closed) return;
    this.#closed = true;
    if (this.#source !== null && typeof this.#source.closeSync === "function") {
      this.#source.closeSync();
    }
  }

  async close(): Promise<void> {
    if (this.#closed) return;
    this.#closed = true;
    if (this.#source !== null && typeof this.#source.close === "function") {
      await this.#source.close();
    } else if (this.#source !== null && typeof this.#source.closeSync === "function") {
      this.#source.closeSync();
    }
  }

  [Symbol.dispose](): void {
    this.closeSync();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

// ============================================================================
// VirtualFileSystemPromises
// ============================================================================

export class VirtualFileSystemPromises {
  #vfs: VirtualFileSystem;

  constructor(vfs: VirtualFileSystem) {
    this.#vfs = vfs;
  }

  async readFile(filePath: PathLike, options?: ReadFileOptions | string): Promise<Buffer | string> {
    return this.#vfs.readFileSync(filePath, options);
  }

  async writeFile(filePath: PathLike, data: FileData, options?: WriteFileOptions | string): Promise<void> {
    this.#vfs.writeFileSync(filePath, data, options);
  }

  async appendFile(filePath: PathLike, data: FileData, options?: WriteFileOptions | string): Promise<void> {
    this.#vfs.appendFileSync(filePath, data, options);
  }

  async stat(filePath: PathLike, options?: StatOptions): Promise<VfsStats | undefined> {
    return this.#vfs.statSync(filePath, options);
  }

  async lstat(filePath: PathLike, options?: StatOptions): Promise<VfsStats | undefined> {
    return this.#vfs.lstatSync(filePath, options);
  }

  async readdir(dirPath: PathLike, options?: ReaddirOptions | string): Promise<string[] | VfsDirent[]> {
    return this.#vfs.readdirSync(dirPath, options);
  }

  async mkdir(dirPath: PathLike, options?: MkdirOptions | number): Promise<string | undefined> {
    return this.#vfs.mkdirSync(dirPath, options);
  }

  async rmdir(dirPath: PathLike): Promise<void> {
    this.#vfs.rmdirSync(dirPath);
  }

  async unlink(filePath: PathLike): Promise<void> {
    this.#vfs.unlinkSync(filePath);
  }

  async rename(oldPath: PathLike, newPath: PathLike): Promise<void> {
    this.#vfs.renameSync(oldPath, newPath);
  }

  async copyFile(src: PathLike, dest: PathLike, mode?: number): Promise<void> {
    this.#vfs.copyFileSync(src, dest, mode);
  }

  async realpath(filePath: PathLike, options?: EncodingOptions | string): Promise<string> {
    return this.#vfs.realpathSync(filePath, options);
  }

  async readlink(linkPath: PathLike, options?: EncodingOptions | string): Promise<string> {
    return this.#vfs.readlinkSync(linkPath, options);
  }

  async symlink(target: PathLike, path: PathLike, type?: string): Promise<void> {
    this.#vfs.symlinkSync(target, path, type);
  }

  async access(filePath: PathLike, mode?: number): Promise<void> {
    this.#vfs.accessSync(filePath, mode);
  }

  async rm(filePath: PathLike, options?: RmOptions): Promise<void> {
    this.#vfs.rmSync(filePath, options);
  }

  async truncate(filePath: PathLike, len: number = 0): Promise<void> {
    this.#vfs.truncateSync(filePath, len);
  }

  async link(existingPath: PathLike, newPath: PathLike): Promise<void> {
    this.#vfs.linkSync(existingPath, newPath);
  }

  async mkdtemp(prefix: string): Promise<string> {
    return this.#vfs.mkdtempSync(prefix);
  }

  async mkstemp(prefix: string): Promise<MkstempResult> {
    return this.#vfs.mkstempSync(prefix);
  }

  async chmod(filePath: PathLike, mode: number): Promise<void> {
    this.#vfs.chmodSync(filePath, mode);
  }

  async chown(filePath: PathLike, uid: number, gid: number): Promise<void> {
    this.#vfs.chownSync(filePath, uid, gid);
  }

  async lchown(filePath: PathLike, uid: number, gid: number): Promise<void> {
    this.#vfs.lchownSync(filePath, uid, gid);
  }

  async utimes(filePath: PathLike, atime: number | Date, mtime: number | Date): Promise<void> {
    this.#vfs.utimesSync(filePath, atime, mtime);
  }

  async lutimes(filePath: PathLike, atime: number | Date, mtime: number | Date): Promise<void> {
    this.#vfs.lutimesSync(filePath, atime, mtime);
  }

  async open(filePath: PathLike, flags: string | number = "r", mode?: number): Promise<VfsFileHandleLike> {
    return this.#vfs.provider.open(this.#vfs._toProviderPath(filePath), flags, mode);
  }

  async lchmod(filePath: PathLike, mode: number): Promise<void> {
    const prov = this.#vfs.provider;
    const p = this.#vfs._toProviderPath(filePath);
    if (prov instanceof MemoryProvider || prov instanceof ComposableProvider || prov instanceof RealFSProvider) {
      prov.lchmodSync(p, mode);
    } else {
      throw createENOSYS("lchmod", p);
    }
  }

  watch(filePath: PathLike, options?: WatchOptions): AsyncGenerator<VfsWatchEvent, void, unknown> {
    return this.#vfs.provider.watchAsync(this.#vfs._toProviderPath(filePath), options);
  }
}

// ============================================================================
// VirtualFileSystem (69 prototype members)
// ============================================================================

let nextLayerId = 0;

export function vfsBase(): string {
  const devNull = os.devNull || "/dev/null";
  return devNull + "/vfs";
}

export class VirtualFileSystem {
  #provider: VirtualProvider;
  #mountPoint: string | null = null;
  #mounted = false;
  #layerId: number;
  #promises: VirtualFileSystemPromises | null = null;
  #fds = new Map<number, VfsFileHandleLike>();
  #nextFd = FIRST_VIRTUAL_FD;

  constructor(providerOrOptions?: VirtualProvider | VfsOptions, _options?: VfsOptions) {
    if (providerOrOptions instanceof VirtualProvider) {
      this.#provider = providerOrOptions;
    } else {
      this.#provider = new MemoryProvider();
    }
    this.#layerId = nextLayerId++;
  }

  get provider(): VirtualProvider {
    return this.#provider;
  }

  get mountPoint(): string | null {
    return this.#mountPoint;
  }

  get mountPointURL(): string | null {
    if (this.#mountPoint === null) return null;
    return "file://" + this.#mountPoint;
  }

  get mounted(): boolean {
    return this.#mounted;
  }

  get readonly(): boolean {
    return this.#provider.readonly;
  }

  get promises(): VirtualFileSystemPromises {
    if (this.#promises === null) {
      this.#promises = new VirtualFileSystemPromises(this);
    }
    return this.#promises;
  }

  mount(): string {
    if (!this.#mounted) {
      this.#mountPoint = `${vfsBase()}/${this.#layerId}`;
      this.#mounted = true;
    }
    return this.#mountPoint!;
  }

  unmount(): void {
    this.#mounted = false;
    this.#mountPoint = null;
  }

  [Symbol.dispose](): void {
    this.unmount();
    for (const handle of this.#fds.values()) {
      handle.closeSync();
    }
    this.#fds.clear();
  }

  shouldHandleNormalized(normalizedInput: string): boolean {
    if (!this.#mounted || this.#mountPoint === null) return false;
    const mp = this.#mountPoint;
    return normalizedInput === mp || normalizedInput.startsWith(mp + "/");
  }

  _toProviderPath(filePath: PathLike): string {
    const raw = normalizePosix(pathToString(filePath));
    if (this.#mounted && this.#mountPoint !== null) {
      if (raw === this.#mountPoint) return "/";
      if (raw.startsWith(this.#mountPoint + "/")) {
        return raw.slice(this.#mountPoint.length);
      }
    }
    return raw;
  }

  #getFd(fd: number, syscall: string): VfsFileHandleLike {
    const handle = this.#fds.get(fd);
    if (!handle || handle.closed) {
      throw createEBADF(syscall);
    }
    return handle;
  }

  // ---- Synchronous FS methods ----

  existsSync(filePath: PathLike): boolean {
    return this.#provider.existsSync(this._toProviderPath(filePath));
  }

  statSync(filePath: PathLike, options?: StatOptions): VfsStats | undefined {
    try {
      return this.#provider.statSync(this._toProviderPath(filePath), options);
    } catch (err) {
      if (options !== undefined && options.throwIfNoEntry === false && err instanceof VfsErrnoError && err.code === "ENOENT") {
        return undefined;
      }
      throw err;
    }
  }

  lstatSync(filePath: PathLike, options?: StatOptions): VfsStats | undefined {
    try {
      return this.#provider.lstatSync(this._toProviderPath(filePath), options);
    } catch (err) {
      if (options !== undefined && options.throwIfNoEntry === false && err instanceof VfsErrnoError && err.code === "ENOENT") {
        return undefined;
      }
      throw err;
    }
  }

  readFileSync(filePath: PathLike, options?: ReadFileOptions | string): Buffer | string {
    return this.#provider.readFileSync(this._toProviderPath(filePath), options);
  }

  writeFileSync(filePath: PathLike, data: FileData, options?: WriteFileOptions | string): void {
    this.#provider.writeFileSync(this._toProviderPath(filePath), data, options);
  }

  appendFileSync(filePath: PathLike, data: FileData, options?: WriteFileOptions | string): void {
    this.#provider.appendFileSync(this._toProviderPath(filePath), data, options);
  }

  readdirSync(dirPath: PathLike, options?: ReaddirOptions | string): string[] | VfsDirent[] {
    return this.#provider.readdirSync(this._toProviderPath(dirPath), options);
  }

  mkdirSync(dirPath: PathLike, options?: MkdirOptions | number): string | undefined {
    return this.#provider.mkdirSync(this._toProviderPath(dirPath), options);
  }

  rmdirSync(dirPath: PathLike): void {
    this.#provider.rmdirSync(this._toProviderPath(dirPath));
  }

  unlinkSync(filePath: PathLike): void {
    this.#provider.unlinkSync(this._toProviderPath(filePath));
  }

  renameSync(oldPath: PathLike, newPath: PathLike): void {
    this.#provider.renameSync(this._toProviderPath(oldPath), this._toProviderPath(newPath));
  }

  copyFileSync(src: PathLike, dest: PathLike, mode?: number): void {
    this.#provider.copyFileSync(this._toProviderPath(src), this._toProviderPath(dest), mode);
  }

  realpathSync(filePath: PathLike, options?: EncodingOptions | string): string {
    return this.#provider.realpathSync(this._toProviderPath(filePath), options);
  }

  readlinkSync(linkPath: PathLike, options?: EncodingOptions | string): string {
    return this.#provider.readlinkSync(this._toProviderPath(linkPath), options);
  }

  symlinkSync(target: PathLike, path: PathLike, type?: string): void {
    this.#provider.symlinkSync(pathToString(target), this._toProviderPath(path), type);
  }

  accessSync(filePath: PathLike, mode?: number): void {
    this.#provider.accessSync(this._toProviderPath(filePath), mode);
  }

  rmSync(filePath: PathLike, options?: RmOptions): void {
    const p = this._toProviderPath(filePath);
    const force = options !== undefined && options.force === true;
    const recursive = options !== undefined && options.recursive === true;
    let st: VfsStats;
    try {
      st = this.#provider.lstatSync(p);
    } catch (err) {
      if (force && err instanceof VfsErrnoError && err.code === "ENOENT") return;
      throw err;
    }
    if (st.isDirectory()) {
      if (!recursive) {
        throw createEISDIR("rm", p);
      }
      const names = this.#provider.readdirSync(p) as string[];
      for (let i = 0; i < names.length; i++) {
        const child = p === "/" ? "/" + names[i]! : p + "/" + names[i]!;
        this.rmSync(child, options);
      }
      this.#provider.rmdirSync(p);
    } else {
      this.#provider.unlinkSync(p);
    }
  }

  truncateSync(filePath: PathLike, len: number = 0): void {
    const p = this._toProviderPath(filePath);
    const handle = this.#provider.openSync(p, "r+");
    try {
      handle.truncateSync(len);
    } finally {
      handle.closeSync();
    }
  }

  ftruncateSync(fd: number, len: number = 0): void {
    this.#getFd(fd, "ftruncate").truncateSync(len);
  }

  linkSync(existingPath: PathLike, newPath: PathLike): void {
    this.#provider.linkSync(this._toProviderPath(existingPath), this._toProviderPath(newPath));
  }

  chmodSync(filePath: PathLike, mode: number): void {
    const p = this._toProviderPath(filePath);
    if (this.#provider instanceof MemoryProvider || this.#provider instanceof ComposableProvider) {
      this.#provider.chmodSync(p, mode);
    } else {
      throw createENOSYS("chmod", p);
    }
  }

  chownSync(filePath: PathLike, uid: number, gid: number): void {
    const p = this._toProviderPath(filePath);
    if (this.#provider instanceof MemoryProvider || this.#provider instanceof ComposableProvider) {
      this.#provider.chownSync(p, uid, gid);
    } else {
      throw createENOSYS("chown", p);
    }
  }

  lchownSync(filePath: PathLike, uid: number, gid: number): void {
    this.#provider.lchownSync(this._toProviderPath(filePath), uid, gid);
  }

  utimesSync(filePath: PathLike, atime: number | Date, mtime: number | Date): void {
    const p = this._toProviderPath(filePath);
    if (this.#provider instanceof MemoryProvider || this.#provider instanceof ComposableProvider) {
      this.#provider.utimesSync(p, atime, mtime);
    } else {
      throw createENOSYS("utimes", p);
    }
  }

  lutimesSync(filePath: PathLike, atime: number | Date, mtime: number | Date): void {
    const p = this._toProviderPath(filePath);
    if (this.#provider instanceof MemoryProvider || this.#provider instanceof ComposableProvider) {
      this.#provider.lutimesSync(p, atime, mtime);
    } else {
      throw createENOSYS("lutimes", p);
    }
  }

  mkdtempSync(prefix: string): string {
    const candidate = `${prefix}${randomSuffix(6)}`;
    this.mkdirSync(candidate);
    return candidate;
  }

  mkstempSync(prefix: string): MkstempResult {
    const candidate = `${prefix}${randomSuffix(6)}`;
    const fd = this.openSync(candidate, "wx+", 0o600);
    return { path: candidate, fd };
  }

  opendirSync(dirPath: PathLike, _options?: { encoding?: string }): VfsDir {
    const p = this._toProviderPath(dirPath);
    const entries = this.#provider.readdirSync(p, { withFileTypes: true }) as VfsDirent[];
    return new VfsDir(pathToString(dirPath), entries);
  }

  async openAsBlob(filePath: PathLike, options?: OpenAsBlobOptions): Promise<Blob> {
    const data = this.#provider.readFileSync(this._toProviderPath(filePath));
    const buf = typeof data === "string" ? textEncoder.encode(data) : data;
    if (options !== undefined && options.type !== undefined) {
      return new Blob([buf], { type: options.type });
    }
    return new Blob([buf]);
  }

  // ---- File descriptor methods ----

  openSync(filePath: PathLike, flags: string | number = "r", mode?: number): number {
    const handle = this.#provider.openSync(this._toProviderPath(filePath), flags, mode);
    const fd = this.#nextFd++;
    this.#fds.set(fd, handle);
    return fd;
  }

  closeSync(fd: number): void {
    const handle = this.#getFd(fd, "close");
    handle.closeSync();
    this.#fds.delete(fd);
  }

  readSync(
    fd: number,
    buffer: Uint8Array,
    offset: number = 0,
    length?: number,
    position: number | null = null,
  ): number {
    const handle = this.#getFd(fd, "read");
    const len = length !== undefined ? length : buffer.byteLength - offset;
    return handle.readSync(buffer, offset, len, position);
  }

  writeSync(
    fd: number,
    buffer: Uint8Array | string,
    offset: number = 0,
    length?: number,
    position: number | null = null,
  ): number {
    const handle = this.#getFd(fd, "write");
    const bytes = typeof buffer === "string" ? textEncoder.encode(buffer) : buffer;
    const off = typeof buffer === "string" ? 0 : offset;
    const len = length !== undefined ? length : bytes.byteLength - off;
    return handle.writeSync(bytes, off, len, position);
  }

  fstatSync(fd: number, options?: StatOptions): VfsStats {
    return this.#getFd(fd, "fstat").statSync(options);
  }

  // ---- Callback-based async FS methods ----

  readFile(
    filePath: PathLike,
    optionsOrCb: ReadFileOptions | string | ((err: Error | null, data?: Buffer | string) => void),
    callback?: (err: Error | null, data?: Buffer | string) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.readFileSync(filePath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  writeFile(
    filePath: PathLike,
    data: FileData,
    optionsOrCb: WriteFileOptions | string | ((err: Error | null) => void),
    callback?: (err: Error | null) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        this.writeFileSync(filePath, data, opts);
        cb(null);
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  stat(
    filePath: PathLike,
    optionsOrCb: StatOptions | ((err: Error | null, stats?: VfsStats) => void),
    callback?: (err: Error | null, stats?: VfsStats) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.statSync(filePath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  lstat(
    filePath: PathLike,
    optionsOrCb: StatOptions | ((err: Error | null, stats?: VfsStats) => void),
    callback?: (err: Error | null, stats?: VfsStats) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.lstatSync(filePath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  readdir(
    dirPath: PathLike,
    optionsOrCb: ReaddirOptions | string | ((err: Error | null, files?: string[] | VfsDirent[]) => void),
    callback?: (err: Error | null, files?: string[] | VfsDirent[]) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.readdirSync(dirPath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  realpath(
    filePath: PathLike,
    optionsOrCb: EncodingOptions | string | ((err: Error | null, resolvedPath?: string) => void),
    callback?: (err: Error | null, resolvedPath?: string) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.realpathSync(filePath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  readlink(
    linkPath: PathLike,
    optionsOrCb: EncodingOptions | string | ((err: Error | null, linkString?: string) => void),
    callback?: (err: Error | null, linkString?: string) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.readlinkSync(linkPath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  access(
    filePath: PathLike,
    modeOrCb: number | ((err: Error | null) => void),
    callback?: (err: Error | null) => void,
  ): void {
    const cb = typeof modeOrCb === "function" ? modeOrCb : callback!;
    const mode = typeof modeOrCb === "function" ? undefined : modeOrCb;
    queueMicrotask(() => {
      try {
        this.accessSync(filePath, mode);
        cb(null);
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  open(
    filePath: PathLike,
    flagsOrCb: string | number | ((err: Error | null, fd?: number) => void),
    modeOrCb?: number | ((err: Error | null, fd?: number) => void),
    callback?: (err: Error | null, fd?: number) => void,
  ): void {
    let flags: string | number = "r";
    let mode: number | undefined = undefined;
    let cb: (err: Error | null, fd?: number) => void;
    if (typeof flagsOrCb === "function") {
      cb = flagsOrCb;
    } else {
      flags = flagsOrCb;
      if (typeof modeOrCb === "function") {
        cb = modeOrCb;
      } else {
        mode = modeOrCb;
        cb = callback!;
      }
    }
    queueMicrotask(() => {
      try {
        cb(null, this.openSync(filePath, flags, mode));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  close(fd: number, callback?: (err: Error | null) => void): void {
    queueMicrotask(() => {
      try {
        this.closeSync(fd);
        if (callback) callback(null);
      } catch (err) {
        if (callback) callback(err as Error);
      }
    });
  }

  read(
    fd: number,
    buffer: Uint8Array,
    offset: number,
    length: number,
    position: number | null,
    callback: (err: Error | null, bytesRead?: number, buffer?: Uint8Array) => void,
  ): void {
    queueMicrotask(() => {
      try {
        const n = this.readSync(fd, buffer, offset, length, position);
        callback(null, n, buffer);
      } catch (err) {
        callback(err as Error);
      }
    });
  }

  write(
    fd: number,
    buffer: Uint8Array | string,
    offset: number,
    length: number,
    position: number | null,
    callback: (err: Error | null, bytesWritten?: number, buffer?: Uint8Array | string) => void,
  ): void {
    queueMicrotask(() => {
      try {
        const n = this.writeSync(fd, buffer, offset, length, position);
        callback(null, n, buffer);
      } catch (err) {
        callback(err as Error);
      }
    });
  }

  rm(
    filePath: PathLike,
    optionsOrCb: RmOptions | ((err: Error | null) => void),
    callback?: (err: Error | null) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        this.rmSync(filePath, opts);
        cb(null);
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  fstat(
    fd: number,
    optionsOrCb: StatOptions | ((err: Error | null, stats?: VfsStats) => void),
    callback?: (err: Error | null, stats?: VfsStats) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.fstatSync(fd, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  truncate(
    filePath: PathLike,
    lenOrCb: number | ((err: Error | null) => void),
    callback?: (err: Error | null) => void,
  ): void {
    const cb = typeof lenOrCb === "function" ? lenOrCb : callback!;
    const len = typeof lenOrCb === "function" ? 0 : lenOrCb;
    queueMicrotask(() => {
      try {
        this.truncateSync(filePath, len);
        cb(null);
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  ftruncate(
    fd: number,
    lenOrCb: number | ((err: Error | null) => void),
    callback?: (err: Error | null) => void,
  ): void {
    const cb = typeof lenOrCb === "function" ? lenOrCb : callback!;
    const len = typeof lenOrCb === "function" ? 0 : lenOrCb;
    queueMicrotask(() => {
      try {
        this.ftruncateSync(fd, len);
        cb(null);
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  link(existingPath: PathLike, newPath: PathLike, callback: (err: Error | null) => void): void {
    queueMicrotask(() => {
      try {
        this.linkSync(existingPath, newPath);
        callback(null);
      } catch (err) {
        callback(err as Error);
      }
    });
  }

  mkdtemp(
    prefix: string,
    optionsOrCb: EncodingOptions | string | ((err: Error | null, directory?: string) => void),
    callback?: (err: Error | null, directory?: string) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    queueMicrotask(() => {
      try {
        cb(null, this.mkdtempSync(prefix));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  mkstemp(
    prefix: string,
    optionsOrCb: EncodingOptions | string | ((err: Error | null, result?: MkstempResult) => void),
    callback?: (err: Error | null, result?: MkstempResult) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    queueMicrotask(() => {
      try {
        cb(null, this.mkstempSync(prefix));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  opendir(
    dirPath: PathLike,
    optionsOrCb: { encoding?: string } | ((err: Error | null, dir?: VfsDir) => void),
    callback?: (err: Error | null, dir?: VfsDir) => void,
  ): void {
    const cb = typeof optionsOrCb === "function" ? optionsOrCb : callback!;
    const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
    queueMicrotask(() => {
      try {
        cb(null, this.opendirSync(dirPath, opts));
      } catch (err) {
        cb(err as Error);
      }
    });
  }

  // ---- Streams & Watchers ----

  createReadStream(filePath: PathLike, options?: ReadStreamOptions | string): Readable {
    const opts: ReadStreamOptions = typeof options === "string" ? { encoding: options } : (options ?? {});
    const p = this._toProviderPath(filePath);
    const start = opts.start ?? 0;
    const end = opts.end;
    const chunkSize = opts.highWaterMark ?? 65536;
    let offset = start;
    let data: Uint8Array | null = null;
    const provider = this.#provider;

    return new Readable({
      highWaterMark: chunkSize,
      read(): void {
        try {
          if (data === null) {
            const raw = provider.readFileSync(p);
            data = typeof raw === "string" ? textEncoder.encode(raw) : raw;
          }
          const limit = end !== undefined ? Math.min(end + 1, data.byteLength) : data.byteLength;
          if (offset >= limit) {
            this.push(null);
            return;
          }
          const sliceEnd = Math.min(offset + chunkSize, limit);
          const chunk = Buffer.from(data.subarray(offset, sliceEnd));
          offset = sliceEnd;
          this.push(opts.encoding ? chunk.toString(opts.encoding as BufferEncoding) : chunk);
        } catch (err) {
          this.destroy(err as Error);
        }
      },
    });
  }

  createWriteStream(filePath: PathLike, options?: WriteStreamOptions | string): Writable {
    const opts: WriteStreamOptions = typeof options === "string" ? { encoding: options } : (options ?? {});
    const p = this._toProviderPath(filePath);
    const flags = opts.flags ?? "w";
    const mode = opts.mode;
    const provider = this.#provider;
    let handle: VfsFileHandleLike | null = null;

    return new Writable({
      highWaterMark: opts.highWaterMark ?? 16384,
      write(chunk: unknown, encoding: string, callback: (err?: Error | null) => void): void {
        try {
          if (handle === null) {
            handle = provider.openSync(p, flags, mode);
            if (opts.start !== undefined) {
              handle.position = opts.start;
            }
          }
          const bytes = typeof chunk === "string"
            ? toBytes(chunk, encoding)
            : (chunk instanceof Uint8Array ? chunk : toBytes(String(chunk)));
          handle.writeSync(bytes, 0, bytes.byteLength, null);
          callback(null);
        } catch (err) {
          callback(err as Error);
        }
      },
      final(callback: (err?: Error | null) => void): void {
        try {
          if (handle === null) {
            handle = provider.openSync(p, flags, mode);
          }
          handle.closeSync();
          handle = null;
          callback(null);
        } catch (err) {
          callback(err as Error);
        }
      },
    });
  }

  watch(
    filePath: PathLike,
    optionsOrListener?: WatchOptions | WatchListener,
    listener?: WatchListener,
  ): VfsWatcher {
    const opts = typeof optionsOrListener === "function" ? undefined : optionsOrListener;
    const fn = typeof optionsOrListener === "function" ? optionsOrListener : listener;
    const watcher = this.#provider.watch(this._toProviderPath(filePath), opts);
    if (fn) {
      watcher.on("change", fn);
    }
    return watcher;
  }

  watchFile(
    filePath: PathLike,
    optionsOrListener: WatchFileOptions | StatWatchListener,
    listener?: StatWatchListener,
  ): void {
    const opts = typeof optionsOrListener === "function" ? undefined : optionsOrListener;
    const fn = typeof optionsOrListener === "function" ? optionsOrListener : listener;
    this.#provider.watchFile(this._toProviderPath(filePath), opts, fn);
  }

  unwatchFile(filePath: PathLike, listener?: StatWatchListener): void {
    this.#provider.unwatchFile(this._toProviderPath(filePath), listener);
  }
}

// ============================================================================
// Top-level Factory & Provider Registry
// ============================================================================

const registeredProviders: RegisteredProviderEntry[] = [];

export function registerProvider(entry: RegisteredProviderEntry): void {
  if (entry === null || entry === undefined || typeof entry !== "object") {
    throw invalidArgType("entry", "object", entry);
  }
  if (typeof entry.name !== "string") {
    throw invalidArgType("entry.name", "string", entry.name);
  }
  if (typeof entry.canHandle !== "function") {
    throw invalidArgType("entry.canHandle", "function", entry.canHandle);
  }
  if (typeof entry.create !== "function") {
    throw invalidArgType("entry.create", "function", entry.create);
  }
  registeredProviders.unshift({
    name: entry.name,
    canHandle: entry.canHandle,
    create: entry.create,
  });
}

export function create(
  providerOrOptions?: VirtualProvider | VfsOptions,
  options?: VfsOptions,
): VirtualFileSystem {
  if (providerOrOptions instanceof VirtualProvider) {
    return new VirtualFileSystem(providerOrOptions, options);
  }
  if (providerOrOptions !== undefined && providerOrOptions !== null && typeof providerOrOptions === "object") {
    return new VirtualFileSystem(undefined, providerOrOptions);
  }
  return new VirtualFileSystem(undefined, options);
}
