// raylib's own file system helpers, as one object.
//
// `node:fs` and `node:path` are here too and are better at most of this. What
// these are for is the two things they cannot do: `files.appDirectory` is where
// the executable is rather than where it was run from, which is how a game
// finds the assets beside it however it was launched, and `files.dropped` is
// what the window was handed.
//
// The rest is included because a program already reaching for one of those
// should not have to import two modules to also ask whether a path exists.

import * as raw from "./raw/core";

class Files {
  exists(path: string): boolean { return raw.fileExists(path); }
  isDirectory(path: string): boolean { return raw.directoryExists(path); }
  /// Hidden by the operating system: a dot-file here, the attribute on Windows.
  isHidden(path: string): boolean { return raw.isFileHidden(path); }
  /// Whether the extension matches, case-insensitively. `".png"` and
  /// `".png;.jpg"` both work, which is what a drop handler filters with.
  hasExtension(path: string, extensions: string): boolean {
    return raw.isFileExtension(path, extensions);
  }

  extension(path: string): string { return raw.getFileExtension(path); }
  name(path: string): string { return raw.getFileName(path); }
  stem(path: string): string { return raw.getFileNameWithoutExt(path); }
  directory(path: string): string { return raw.getDirectoryPath(path); }
  parent(path: string): string { return raw.getPrevDirectoryPath(path); }

  size(path: string): number { return raw.getFileLength(path); }
  /// Seconds since the epoch, which is what `Date` takes a thousand of.
  modified(path: string): number { return raw.getFileModTime(path); }

  /// Where the executable is, which is not where it was run from. A game
  /// launched from a menu has a working directory of `/`, and its textures are
  /// still beside it.
  get appDirectory(): string { return raw.getApplicationDirectory(); }
  get workingDirectory(): string { return raw.getWorkingDirectory(); }
  set workingDirectory(v: string) { raw.changeDirectory(v); }

  /// Everything in a directory. `filter` is an extension list such as
  /// `".png;.jpg"`, or `"DIR"` for the directories alone; leave it out for
  /// everything. Strings this runtime owns, so nothing has to be unloaded.
  list(path: string, filter?: string, recursive = false): string[] {
    if (filter === undefined) return raw.loadDirectoryFiles(path);
    return raw.loadDirectoryFilesEx(path, filter, recursive);
  }

  /// The files dropped on the window this frame, or an empty list.
  get dropped(): string[] {
    return raw.isFileDropped() ? raw.loadDroppedFiles() : [];
  }

  read(path: string): Uint8Array { return raw.loadFileData(path); }
  readText(path: string): string { return raw.loadFileText(path); }
  write(path: string, data: Uint8Array): boolean {
    return raw.saveFileData(path, data, data.length);
  }
  writeText(path: string, text: string): boolean {
    return raw.saveFileText(path, text);
  }

  /// Deflate, which is raylib's own and not `node:zlib`'s. Here because
  /// `rres` and raylib's own formats use it and a program reading one needs
  /// the same decompressor.
  compress(data: Uint8Array): Uint8Array { return raw.compressData(data); }
  decompress(data: Uint8Array): Uint8Array { return raw.decompressData(data); }
  encodeBase64(data: Uint8Array): string {
    // raylib reports the encoded length through an out-parameter as well as
    // answering the string, and the string is NUL-terminated either way.
    return raw.encodeDataBase64(data, data.length, sizeOut);
  }
  decodeBase64(text: string): Uint8Array { return raw.decodeDataBase64(text); }
}

// The out-parameter `encodeBase64` has to pass and does not read.
const sizeOut = new Int32Array(1);

export const files = new Files();
