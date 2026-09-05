/** The engineering notes, as a reader meets them: a title and a sentence
 *  saying what is in it. The repository spells these `docs/design/<id>.md`,
 *  which is not a thing to put in front of a reader, so the mapping lives
 *  here and the file name never reaches a page. */
export interface DeepDive {
  id: string;
  title: string;
  blurb: string;
}

export const DEEP_DIVES: DeepDive[] = [
  { id: 'contract', title: 'The compatibility contract', blurb: 'What is promised against node, and every divergence named.' },
  { id: 'types', title: 'The type system', blurb: 'What is inferred, what is refused, and why there is no `any`.' },
  { id: 'classes', title: 'Classes and the closed world', blurb: 'Nominal classes, vtables, and when a call is direct.' },
  { id: 'generics', title: 'Generics', blurb: 'Monomorphisation, and the shapes that survive it.' },
  { id: 'refcount', title: 'Reference counting', blurb: 'Perceus-style counting placed by liveness, and what borrowing removes.' },
  { id: 'optimisations', title: 'What the types buy', blurb: 'Representation, bounds checks, escape analysis, devirtualisation.' },
  { id: 'unwinding', title: 'Exceptions and unwinding', blurb: 'Table-driven unwinding with the project’s own personality routine.' },
  { id: 'concurrency', title: 'Async, timers and the loop', blurb: 'State machines over counted frames, and the ordering rules.' },
  { id: 'threads', title: 'Workers and tsllvm:parallel', blurb: 'Workers as pthreads, and callbacks lifted into thread entry points.' },
  { id: 'modules', title: 'Modules and resolution', blurb: 'Specifiers, declaration files, cycles, and the second entry point.' },
  { id: 'io', title: 'The runtime a server needs', blurb: 'The event loop, files, and the C runtime a program links.' },
  { id: 'http', title: 'HTTP, JSON and the API server', blurb: 'The server, the request body, fetch and HTTP/2.' },
  { id: 'network', title: 'Sockets, events and WebSockets', blurb: 'Event-shaped sockets, SSE and EventTarget.' },
  { id: 'crypto', title: 'Crypto, TLS and compression', blurb: 'BoringSSL, TLS as a transform on a socket, zlib-ng and nghttp2.' },
  { id: 'web', title: 'The Web platform surface', blurb: 'The globals a browser and node share, treated as one surface.' },
  { id: 'extend', title: 'Extending a surface', blurb: 'Declaration merging, and what a program may add.' },
  { id: 'sqlite', title: 'SQLite, and SQL checked while compiling', blurb: 'Statements prepared by sqlite’s own preparer at build time.' },
  { id: 'postgres', title: 'Postgres over its own socket', blurb: 'The protocol client, and libpg_query binding names and types.' },
  { id: 'ffi', title: 'Foreign functions', blurb: 'The C boundary a program reaches directly.' },
  { id: 'napi', title: 'Node-API addons', blurb: 'A .node addon linked while compiling, byte-identical to node.' },
  { id: 'test-runner', title: 'The test runner', blurb: '`node:test` as a tree of closures, and `tsllvm test`.' },
  { id: 'cli', title: 'The command line', blurb: '`tsllvm.toml`, the cache, and cross-compilation.' },
  { id: 'intl', title: 'Intl over ICU', blurb: 'ICU4C sliced down to the locales a program names.' },
  { id: 'temporal', title: 'Temporal', blurb: 'A library behind a global, with the time zone database read off the machine.' },
  { id: 'gfx', title: 'Graphics: raylib bound whole', blurb: 'The headers bound entirely, and a loop that draws.' },
  { id: 'tui', title: 'The terminal', blurb: 'A widget tree, grapheme widths, and a frame in microseconds.' },
  { id: 'wasm', title: 'WebAssembly, compiled', blurb: 'A .wasm module lowered to LLVM functions beside the TypeScript.' },
];

export const DIVE_TITLE: Record<string, string> = Object.fromEntries(DEEP_DIVES.map((d) => [d.id, d.title]));
