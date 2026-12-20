/** The engineering notes, as a reader meets them: a title and a sentence
 *  saying what is in it. The repository spells these `docs/design/<id>.md`,
 *  which is not a thing to put in front of a reader, so the mapping lives
 *  here and the file name never reaches a page. */
export interface DeepDive {
  id: string;
  title: string;
  blurb: string;
  area: 'compiler' | 'runtime' | 'platform';
}

export const DEEP_DIVES: DeepDive[] = [
  { id: 'contract', title: 'The compatibility contract', blurb: 'What is promised against node, and every divergence named.', area: 'compiler' },
  { id: 'checker', title: 'The check stage', blurb: 'Full tsc rules ported over oxc, running inside the compiler graph.', area: 'compiler' },
  { id: 'types', title: 'The type system', blurb: 'What is inferred, what is refused, and why there is no `any`.', area: 'compiler' },
  { id: 'classes', title: 'Classes and the closed world', blurb: 'Nominal classes, vtables, and when a call is direct.', area: 'compiler' },
  { id: 'generics', title: 'Generics', blurb: 'Monomorphisation, and the shapes that survive it.', area: 'compiler' },
  { id: 'refcount', title: 'Reference counting', blurb: 'Perceus-style counting placed by liveness, and what borrowing removes.', area: 'compiler' },
  { id: 'optimisations', title: 'What the types buy', blurb: 'Representation, bounds checks, escape analysis, devirtualisation.', area: 'compiler' },
  { id: 'unwinding', title: 'Exceptions and unwinding', blurb: 'Table-driven unwinding with the project’s own personality routine.', area: 'compiler' },
  { id: 'modules', title: 'Modules and resolution', blurb: 'Specifiers, declaration files, cycles, and the second entry point.', area: 'compiler' },
  { id: 'extend', title: 'Extending a surface', blurb: 'Declaration merging, and what a program may add.', area: 'compiler' },
  { id: 'conditional-compilation', title: 'Conditional compilation', blurb: 'Target and feature evaluation over ferrits:build and Ferrits.build at compile time.', area: 'compiler' },
  { id: 'ecmascript', title: 'ECMAScript & Test262', blurb: 'Cumulative ECMA-262 through ES2027, tracked against the pinned spec and full Test262 corpus.', area: 'compiler' },
  { id: 'runtime', title: 'Runtime layering', blurb: 'TypeScript first under lib/, minimal Tier-1 native C core.', area: 'runtime' },
  { id: 'concurrency', title: 'Async, timers and the loop', blurb: 'State machines over counted frames, and the ordering rules.', area: 'runtime' },
  { id: 'threads', title: 'Workers and ferrits:parallel', blurb: 'Workers as pthreads, and callbacks lifted into thread entry points.', area: 'runtime' },
  { id: 'io', title: 'The runtime a server needs', blurb: 'The event loop, files, and the modular C runtime a program links.', area: 'runtime' },
  { id: 'http', title: 'HTTP, JSON and the API server', blurb: 'The server, the request body, fetch, HTTP/2 and HTTP/3.', area: 'runtime' },
  { id: 'network', title: 'Sockets, events and WebSockets', blurb: 'Event-shaped sockets, SSE and EventTarget.', area: 'runtime' },
  { id: 'crypto', title: 'Crypto, TLS and compression', blurb: 'BoringSSL, TLS as a transform on a socket, zlib-ng, nghttp2 and ngtcp2.', area: 'runtime' },
  { id: 'web', title: 'The Web platform surface', blurb: 'The globals a browser and node share, treated as one surface.', area: 'runtime' },
  { id: 'sqlite', title: 'SQLite, checked at compile time', blurb: 'Statements prepared by sqlite’s own preparer at build time.', area: 'runtime' },
  { id: 'postgres', title: 'Postgres over its own socket', blurb: 'The protocol client, and libpg_query binding names and types.', area: 'runtime' },
  { id: 'intl', title: 'Intl over ICU', blurb: 'ICU4C sliced down to the locales a program names.', area: 'runtime' },
  { id: 'temporal', title: 'Temporal', blurb: 'A library behind a global, with the time zone database read off the machine.', area: 'runtime' },
  { id: 'ffi', title: 'Foreign functions (node:ffi)', blurb: 'ABI-verified direct C calls into shared libraries through dlsym.', area: 'platform' },
  { id: 'native-packages', title: 'Native C/C++ packages', blurb: 'Declarative [native] manifests in ferrits.toml compiled under FatLTO with NativeHandle RC.', area: 'platform' },
  { id: 'napi', title: 'Node-API addons', blurb: 'A .node addon linked while compiling, byte-identical to node.', area: 'platform' },
  { id: 'wasm', title: 'WebAssembly, compiled', blurb: 'A .wasm module lowered to LLVM functions, plus WASI and browser targets.', area: 'platform' },
  { id: 'webgpu', title: 'WebGPU', blurb: 'Full pinned webgpu.idl over native Dawn and browser navigator.gpu, as globals and exports.', area: 'platform' },
  { id: 'canvas', title: 'Canvas 2D over Skia', blurb: 'GPU-accelerated CanvasRenderingContext2D via Skia Graphite sharing the active WebGPU device.', area: 'platform' },
  { id: 'windowing', title: 'Shared windowing (SDL3)', blurb: 'SDL3 window ownership, IME text composition, typed events, and shared renderer leases.', area: 'platform' },
  { id: 'raylib', title: 'Graphics & physics packages', blurb: '@ferrits/raylib, @ferrits/box2d, @ferrits/box3d, @ferrits/lz4 and @ferrits/stb_image.', area: 'platform' },
  { id: 'tui', title: 'The terminal', blurb: 'A widget tree, grapheme widths, and a frame in microseconds.', area: 'platform' },
  { id: 'audio', title: 'Web Audio', blurb: 'Native audio graph engine held to Chrome’s own specification.', area: 'platform' },
  { id: 'media', title: 'WebCodecs & media', blurb: 'Hardware-accelerated video/audio codecs, streams and capture.', area: 'platform' },
  { id: 'test-runner', title: 'The test runner', blurb: '`node:test` as a tree of closures, and `ferrits test`.', area: 'platform' },
  { id: 'cli', title: 'The command line', blurb: '`ferrits.toml`, modular sysroot cache, and cross-compilation.', area: 'platform' },
];

export const DIVE_TITLE: Record<string, string> = Object.fromEntries(DEEP_DIVES.map((d) => [d.id, d.title]));
