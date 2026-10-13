// engine-lacks: browser a file system that keeps the times a program sets and holds a symlink, the one in a page being memory
// bun-diverges: bun 1.4 truncates a `Stats`'s fraction into its `Date` where
// node rounds it, and has none of the four instants.
// `{ bigint: true }` on every `stat` there is, which answers node's second
// class: a `BigIntStats`, whose every numeric field is a `bigint`.
//
// It is a type of its own because a read of `size` means a different thing on
// each, and one object underneath because the kernel answered once. An inode
// number is 64 bits and a `number` keeps 53 of them, and a time in nanoseconds
// needs 61, so what is stored is what the kernel said and each class reads it
// its own way.
//
// Nothing below prints a time the clock chose or a number the file system
// did: the times are set with `utimes`, and an inode is compared with the
// plain `Stats` of the same file rather than printed.
import * as fs from "node:fs";
import type { BigIntStats, Stats } from "node:fs";
import * as fsp from "node:fs/promises";
import { lstat, open, stat } from "node:fs/promises";

const dir = "fs-stat-bigint-" + process.pid;
fs.mkdirSync(dir);
const file = `${dir}/f.txt`;
const link = `${dir}/link`;
fs.writeFileSync(file, "twelve bytes");
fs.symlinkSync("f.txt", link);
// Half a second, and half a second and a 1024th: both are exact as doubles
// and as nanoseconds, and the second is past the half millisecond where the
// two classes' `Date`s part.
fs.utimesSync(file, 1_600_000_000.5, 1_700_000_000.5009765625);

const big = fs.statSync(file, { bigint: true });
const plain = fs.statSync(file);

console.log(
  typeof big.dev, typeof big.ino, typeof big.mode, typeof big.nlink, typeof big.uid,
  typeof big.gid, typeof big.rdev, typeof big.size, typeof big.blksize, typeof big.blocks,
);
console.log(typeof big.atimeMs, typeof big.mtimeMs, typeof big.ctimeMs, typeof big.birthtimeMs);
console.log(typeof big.atimeNs, typeof big.mtimeNs, typeof big.ctimeNs, typeof big.birthtimeNs);
console.log(typeof plain.ino, typeof plain.size, typeof plain.mtimeMs);

console.log(big.size, big.size * 2n, big.nlink);
console.log(
  big.isFile(), big.isDirectory(), big.isSymbolicLink(), big.isFIFO(), big.isSocket(),
  big.isCharacterDevice(), big.isBlockDevice(),
);

// The same file read both ways. An inode number is 64 bits, which a `bigint`
// holds signed and a `number` rounds to 53: the two agree as the double of the
// unsigned value whatever the bits are, and digit for digit wherever the
// number is small enough to have kept them, which a file system on disk is
// and the one a WASI host presents is not.
console.log(Number(BigInt.asUintN(64, big.ino)) === plain.ino, Number(BigInt.asUintN(64, big.dev)) === plain.dev);
console.log(!Number.isSafeInteger(plain.ino) || String(big.ino) === String(plain.ino));
console.log(Number(big.size) === plain.size, Number(big.mode) === plain.mode);
console.log(Number(big.nlink) === plain.nlink, Number(big.uid) === plain.uid, Number(big.gid) === plain.gid);
console.log(Number(big.rdev) === plain.rdev, Number(big.blksize) === plain.blksize, Number(big.blocks) === plain.blocks);

// The times that were set, to the nanosecond, and the milliseconds node
// derives from them by a `bigint` division: whole, where a `Stats` keeps the
// fraction.
console.log(big.atimeNs, big.mtimeNs);
console.log(big.atimeMs, big.mtimeMs, plain.atimeMs, plain.mtimeMs);
console.log(big.mtimeNs / 1000000n === big.mtimeMs, big.atimeNs / 1000000n === big.atimeMs);
console.log(big.ctimeNs / 1000000n === big.ctimeMs, big.birthtimeNs / 1000000n === big.birthtimeMs);
console.log(big.mtimeNs - big.atimeNs);
// A `Stats` rounds its fraction into the `Date` and a `BigIntStats` has none
// to round, so the two are a millisecond apart for this file.
console.log(big.atime.toISOString(), big.mtime.toISOString(), plain.mtime.toISOString());
console.log(big.mtime.getTime() === Number(big.mtimeMs), plain.mtime.getTime() - big.mtime.getTime());
console.log(big.ctime.getTime() === Number(big.ctimeMs), big.birthtime.getTime() === Number(big.birthtimeMs));
console.log(big.birthtimeNs <= big.ctimeNs, big.ctimeNs > big.mtimeNs);
// The clock's own times, held only to what must be true of them: whole
// milliseconds are never past the fractional ones and never a millisecond
// short of them.
const gap = plain.ctimeMs - Number(big.ctimeMs);
console.log(gap >= 0 && gap <= 1);
// The four instants node hangs on both classes, which are the nanoseconds.
console.log(big.atimeInstant.toString(), big.mtimeInstant.toString());
console.log(big.mtimeInstant.epochNanoseconds === big.mtimeNs, big.mtimeInstant.toString() === plain.mtimeInstant.toString());
console.log(big.ctimeInstant.epochNanoseconds === big.ctimeNs, big.birthtimeInstant.epochNanoseconds === big.birthtimeNs);

// What a program fingerprints a file with, taken apart at the call.
function fingerprint(path: string): string[] {
  const { size, mtimeNs, ctimeNs, ino } = fs.statSync(path, { bigint: true });
  return [String(size), String(mtimeNs), String(ctimeNs), String(ino)];
}
const print = fingerprint(file);
console.log(print.length, print[0], print[1], print[2] === String(big.ctimeNs), print[3] === String(big.ino));

// The link itself, and the file through it.
const linked = fs.lstatSync(link, { bigint: true });
const through = fs.statSync(link, { bigint: true });
console.log(linked.isSymbolicLink(), linked.isFile(), through.isSymbolicLink(), through.isFile());
console.log(through.size === big.size, through.mtimeNs === big.mtimeNs, linked.mtimeNs === big.mtimeNs);

// Both options at once, each deciding part of the type.
const maybe = fs.statSync(file, { bigint: true, throwIfNoEntry: false });
console.log(maybe === undefined ? "missing" : maybe.size);
console.log(fs.statSync(`${dir}/gone`, { bigint: true, throwIfNoEntry: false }) === undefined);
console.log(fs.lstatSync(`${dir}/gone`, { throwIfNoEntry: false, bigint: true }) === undefined);
// `false` written out is the plain class.
console.log(typeof fs.statSync(file, { bigint: false }).size, typeof fs.lstatSync(file, { bigint: false }).ino);
try {
  fs.statSync(`${dir}/gone`, { bigint: true });
} catch (e) {
  console.log((e as NodeJS.ErrnoException).code, (e as Error).message.replace(dir, "<dir>"));
}

// A descriptor.
const fd = fs.openSync(file, "r");
const viaFd = fs.fstatSync(fd, { bigint: true });
console.log(typeof viaFd.size, viaFd.size, viaFd.ino === big.ino, viaFd.mtimeNs === big.mtimeNs);
console.log(typeof fs.fstatSync(fd).size, typeof fs.fstatSync(fd, { bigint: false }).size);
fs.closeSync(fd);

// The promised half, and a handle.
const later = await stat(file, { bigint: true });
console.log(typeof later.size, later.size, later.mtimeNs, later.ino === big.ino);
const laterLink = await lstat(link, { bigint: true });
console.log(laterLink.isSymbolicLink(), typeof laterLink.mode);
console.log(typeof (await stat(file)).size, typeof (await lstat(file, { bigint: false })).size);
const handle = await open(file, "r");
const viaHandle = await handle.stat({ bigint: true });
console.log(typeof viaHandle.size, viaHandle.size, viaHandle.atimeNs, viaHandle.ino === big.ino);
console.log(typeof (await handle.stat()).size, typeof (await handle.stat({ bigint: false })).size);
await handle.close();
try {
  await stat(`${dir}/gone`, { bigint: true });
} catch (e) {
  console.log((e as NodeJS.ErrnoException).code, (e as Error).message.replace(dir, "<dir>"));
}

// A value like any other: named in an annotation, held in an array, settled
// by a promise.
function total(all: BigIntStats[]): bigint {
  let sum = 0n;
  for (const s of all) sum += s.size;
  return sum;
}
const several = await Promise.all([stat(file, { bigint: true }), lstat(link, { bigint: true })]);
console.log(several.length, total(several) === big.size + linked.size, total([big, viaFd, later]));
function newer(a: BigIntStats, b: Stats): boolean {
  return a.mtimeMs >= BigInt(Math.floor(b.mtimeMs));
}
console.log(newer(big, plain));
// Either class in one place, told apart by what a field is.
function sized(s: Stats | BigIntStats): string {
  return typeof s.size === "bigint" ? "bigint " + s.size * 2n : "number " + (s.size + 1);
}
console.log(sized(big), sized(plain), sized(later), [big, plain].map((s) => s.isFile()).join());

// Held as a value there is no call to read `bigint` off, so each of these is
// the plain call.
const follow = print.length > 9;
const pick = follow ? fsp.stat : fsp.lstat;
console.log((await pick(link)).isSymbolicLink(), typeof (await pick(file)).size);
const describe = fs.fstatSync;
const again = fs.openSync(file, "r");
console.log(typeof describe(again).size, describe(again).size);
fs.closeSync(again);

fs.rmSync(dir, { recursive: true });
