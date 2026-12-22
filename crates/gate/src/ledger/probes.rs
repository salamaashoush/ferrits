//! Writing the program that reaches one member.
//!
//! A probe has to reach a member the way a program would: with a receiver of
//! the right type, the imports the surface needs, and arguments the checker
//! will accept. Guessing those blindly leaves most members answering "wrong
//! argument", which says nothing about whether the member is built. So the
//! guessing is a loop: the first round tries prefixes of a palette, and after
//! that the compiler's own error is read and the probe rewritten from it,
//! because the message names the type it wanted. `expected \`number[]\`, found
//! \`number\`` is enough to write the next probe, and two rounds settle almost
//! everything.
//!
//! Three shapes of surface, spelled the way a program spells them:
//!
//! ```text
//! Array.prototype            ([1, 2, 3]).map(...)
//! node:fs                    import * as fs from "node:fs"; fs.readFileSync("a.txt")
//! node:fs.Stats.prototype    (fs.statSync(".")).isFile()
//! URL.prototype              (new URL("http://example.com/")).href
//! ```
//!
//! A surface absent from the receiver table has no receiver a probe can
//! write, and its members are `unclear` with that reason: an honest gap in the
//! ledger beats a receiver that is itself the thing being measured.

use std::collections::BTreeMap;

/// What a probe calls a prototype member on. A surface absent from here is a
/// static one and is named directly.
pub fn receivers() -> BTreeMap<&'static str, &'static str> {
    let mut m: BTreeMap<&'static str, &'static str> = BTreeMap::new();
    // ---- the language
    m.insert("Object.prototype", "({ a: 1 })");
    m.insert("Function.prototype", "((x: number) => x)");
    m.insert("Boolean.prototype", "(true)");
    m.insert("Symbol.prototype", "Symbol(\"s\")");
    m.insert("Number.prototype", "(1)");
    m.insert("BigInt.prototype", "(1n)");
    m.insert("Date.prototype", "new Date(0)");
    m.insert("String.prototype", "\"abc\"");
    // Annotated, and that is the point rather than a detail. A regexp literal
    // with no annotation is `Ty::Regex`, a pattern the builder compiles where
    // it is written; `Ty::RegExp` is one held in a variable and is the only
    // one of the two with a surface.
    m.insert("RegExp.prototype", "(/ab+c/gi as RegExp)");
    m.insert("Array.prototype", "[1, 2, 3]");
    m.insert("Map.prototype", "new Map<string, number>()");
    m.insert("Set.prototype", "new Set<number>()");
    m.insert("WeakMap.prototype", "new WeakMap<object, number>()");
    m.insert("WeakSet.prototype", "new WeakSet<object>()");
    m.insert("WeakRef.prototype", "new WeakRef({ a: 1 })");
    m.insert("FinalizationRegistry.prototype", "new FinalizationRegistry<number>(() => {})");
    m.insert("ArrayBuffer.prototype", "new ArrayBuffer(8)");
    m.insert("SharedArrayBuffer.prototype", "new SharedArrayBuffer(8)");
    m.insert("DataView.prototype", "new DataView(new ArrayBuffer(8))");
    m.insert("Promise.prototype", "Promise.resolve(1)");
    m.insert("Iterator.prototype", "[1, 2, 3].values()");
    m.insert("DisposableStack.prototype", "new DisposableStack()");
    m.insert("AsyncDisposableStack.prototype", "new AsyncDisposableStack()");
    for e in ["Error", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError"] {
        m.insert(leak(format!("{e}.prototype")), leak(format!("new {e}(\"e\")")));
    }
    m.insert("AggregateError.prototype", "new AggregateError([], \"e\")");
    m.insert("SuppressedError.prototype", "new SuppressedError(1, 2, \"e\")");
    for w in WIDTHS {
        m.insert(leak(format!("{w}Array.prototype")), leak(format!("new {w}Array(4)")));
    }
    // Temporal's instances are made by a static rather than by `new`, and
    // each needs different arguments, so they are named rather than derived.
    m.insert("Temporal.Instant.prototype", "Temporal.Instant.fromEpochMilliseconds(0)");
    m.insert("Temporal.Duration.prototype", "Temporal.Duration.from({ hours: 1 })");
    m.insert("Temporal.PlainDate.prototype", "new Temporal.PlainDate(2026, 1, 1)");
    m.insert("Temporal.PlainTime.prototype", "new Temporal.PlainTime(1, 0, 0)");
    m.insert("Temporal.PlainDateTime.prototype", "new Temporal.PlainDateTime(2026, 1, 1)");
    m.insert("Temporal.PlainYearMonth.prototype", "new Temporal.PlainYearMonth(2026, 1)");
    m.insert("Temporal.PlainMonthDay.prototype", "new Temporal.PlainMonthDay(1, 1)");
    m.insert("Temporal.ZonedDateTime.prototype", "(new Temporal.PlainDateTime(2026, 1, 1)).toZonedDateTime(\"UTC\")");
    // `Intl`'s instances are all `new C(locales, options)`, and every one of
    // them formats something different.
    m.insert("Intl.NumberFormat.prototype", "new Intl.NumberFormat(\"en\")");
    m.insert("Intl.DateTimeFormat.prototype", "new Intl.DateTimeFormat(\"en\")");
    m.insert("Intl.Collator.prototype", "new Intl.Collator(\"en\")");
    m.insert("Intl.PluralRules.prototype", "new Intl.PluralRules(\"en\")");
    m.insert("Intl.ListFormat.prototype", "new Intl.ListFormat(\"en\")");
    m.insert("Intl.RelativeTimeFormat.prototype", "new Intl.RelativeTimeFormat(\"en\")");
    m.insert("Intl.DisplayNames.prototype", "new Intl.DisplayNames(\"en\", { type: \"region\" })");
    m.insert("Intl.Segmenter.prototype", "new Intl.Segmenter(\"en\")");
    m.insert("Intl.Locale.prototype", "new Intl.Locale(\"en\")");
    m.insert("Intl.DurationFormat.prototype", "new Intl.DurationFormat(\"en\")");
    // ---- the web globals
    m.insert("URL.prototype", "new URL(\"http://example.com/a?b=1\")");
    m.insert("URLSearchParams.prototype", "new URLSearchParams(\"a=1&b=2\")");
    m.insert("URLPattern.prototype", "new URLPattern(\"/a/:b\")");
    m.insert("BroadcastChannel.prototype", "new BroadcastChannel(\"x\")");
    m.insert("Headers.prototype", "new Headers({ a: \"1\" })");
    m.insert("Request.prototype", "new Request(\"http://example.com/\")");
    m.insert("Response.prototype", "new Response(\"x\")");
    m.insert("Blob.prototype", "new Blob([\"a\"])");
    m.insert("File.prototype", "new File([\"a\"], \"a.txt\")");
    m.insert("FormData.prototype", "new FormData()");
    m.insert("TextEncoder.prototype", "new TextEncoder()");
    m.insert("TextDecoder.prototype", "new TextDecoder()");
    m.insert("TextEncoderStream.prototype", "new TextEncoderStream()");
    m.insert("TextDecoderStream.prototype", "new TextDecoderStream()");
    m.insert("CompressionStream.prototype", "new CompressionStream(\"gzip\")");
    m.insert("DecompressionStream.prototype", "new DecompressionStream(\"gzip\")");
    m.insert("AbortController.prototype", "new AbortController()");
    m.insert("AbortSignal.prototype", "new AbortController().signal");
    m.insert("Event.prototype", "new Event(\"x\")");
    m.insert("CustomEvent.prototype", "new CustomEvent(\"x\")");
    m.insert("EventTarget.prototype", "new EventTarget()");
    m.insert("MessageEvent.prototype", "new MessageEvent(\"x\")");
    m.insert("ErrorEvent.prototype", "new ErrorEvent(\"x\")");
    m.insert("CloseEvent.prototype", "new CloseEvent(\"x\")");
    m.insert("ReadableStream.prototype", "new ReadableStream<Uint8Array>({ pull(c) { c.close(); } })");
    m.insert("WritableStream.prototype", "new WritableStream<Uint8Array>({ write(chunk) {} })");
    m.insert("TransformStream.prototype", "new TransformStream<Uint8Array, Uint8Array>({ transform(chunk, c) { c.enqueue(chunk); } })");
    m.insert("ReadableStreamDefaultReader.prototype", "new ReadableStream<Uint8Array>({ pull(c) { c.close(); } }).getReader()");
    m.insert("ReadableStreamBYOBReader.prototype", "new ReadableStreamBYOBReader(new ReadableStream<Uint8Array>({ type: \"bytes\" }))");
    m.insert("ReadableByteStreamController.prototype", "new ReadableByteStreamController()");
    m.insert("ReadableStreamBYOBRequest.prototype", "new ReadableStreamBYOBRequest()");
    m.insert("WritableStreamDefaultWriter.prototype", "new WritableStream<Uint8Array>({ write(chunk) {} }).getWriter()");
    m.insert("ByteLengthQueuingStrategy.prototype", "new ByteLengthQueuingStrategy({ highWaterMark: 1 })");
    m.insert("CountQueuingStrategy.prototype", "new CountQueuingStrategy({ highWaterMark: 1 })");
    m.insert("MessageChannel.prototype", "new MessageChannel()");
    m.insert("MessagePort.prototype", "new MessageChannel().port1");
    m.insert("BroadcastChannel.prototype", "new BroadcastChannel(\"x\")");
    m.insert("WebSocket.prototype", "new WebSocket(\"ws://127.0.0.1:1/\")");
    m.insert("EventSource.prototype", "new EventSource(\"http://127.0.0.1:1/\")");
    m.insert("DOMException.prototype", "new DOMException(\"m\")");
    m.insert("QuotaExceededError.prototype", "new QuotaExceededError(\"q\")");
    m.insert("Performance.prototype", "performance");
    m.insert("PerformanceEntry.prototype", "new PerformanceEntry(\"m\", \"mark\", 0, 1)");
    m.insert("PerformanceMark.prototype", "new PerformanceMark(\"m\")");
    m.insert("PerformanceMeasure.prototype", "new PerformanceMeasure(\"m\", 0, 1)");
    m.insert("PerformanceObserver.prototype", "new PerformanceObserver(() => {})");
    m.insert("PerformanceObserverEntryList.prototype", "new PerformanceObserverEntryList([])");
    m.insert("PerformanceResourceTiming.prototype", "new PerformanceResourceTiming(\"r\")");
    m.insert("Crypto.prototype", "crypto");
    m.insert("CryptoKey.prototype", "await crypto.subtle.generateKey({ name: \"AES-GCM\", length: 256 }, true, [\"encrypt\"])");
    m.insert("SubtleCrypto.prototype", "crypto.subtle");
    m.insert("Navigator.prototype", "navigator");
    m.insert("Storage.prototype", "(localStorage)");
    // ---- node's classes, reached through the module's own constructors
    m.insert("node:buffer.Buffer.prototype", "Buffer.alloc(4)");
    m.insert("Buffer.prototype", "Buffer.alloc(4)");
    m.insert("node:fs.Stats.prototype", "fs.statSync(\".\")");
    m.insert("node:fs.Dirent.prototype", "fs.readdirSync(\".\", { withFileTypes: true })[0]!");
    m.insert("node:fs.Dir.prototype", "fs.opendirSync(\".\")");
    m.insert("node:fs.ReadStream.prototype", "fs.createReadStream(\"a.txt\")");
    m.insert("node:fs.WriteStream.prototype", "fs.createWriteStream(\"a.txt\")");
    m.insert("node:fs.FSWatcher.prototype", "fs.watch(\".\")");
    m.insert("node:fs.StatWatcher.prototype", "fs.watchFile(\"a.txt\", () => {})");
    m.insert("node:fs/promises.FileHandle.prototype", "await fsp.open(\"a.txt\")");
    m.insert("node:events.EventEmitter.prototype", "new EventEmitter()");
    m.insert("node:net.Socket.prototype", "net.connect(1, \"127.0.0.1\")");
    m.insert("node:net.Server.prototype", "net.createServer()");
    m.insert("node:net.BlockList.prototype", "new net.BlockList()");
    m.insert("node:net.BoundSocket.prototype", "new net.BoundSocket()");
    m.insert("node:url.Url.prototype", "new url.Url()");
    m.insert("node:url.URLPatternList.prototype", "new url.URLPatternList([new URLPattern(\"/a/:b\")])");
    m.insert("node:util.MIMEType.prototype", "new util.MIMEType(\"text/plain\")");
    m.insert("node:util.MIMEParams.prototype", "new util.MIMEType(\"text/plain;a=1\").params");
    m.insert("node:diagnostics_channel.BoundedChannel.prototype", "diagnostics_channel.boundedChannel(\"x\")");
    m.insert("node:assert.Assert.prototype", "new assert.Assert()");
    m.insert("node:assert.AssertionError.prototype", "new assert.AssertionError({ message: \"e\" })");
    m.insert("node:tty.ReadStream.prototype", "(process.stdin)");
    m.insert("node:tty.WriteStream.prototype", "(process.stdout)");
    m.insert("node:console.Console.prototype", "new console_.Console(process.stdout)");
    m.insert("node:module.Module.prototype", "new module_.Module(\"a\")");
    m.insert("node:module.SourceMap.prototype", "new module_.SourceMap({ file: \"a.js\", version: 3, sources: [], names: [], mappings: \"\" })");
    m.insert("node:dns.Resolver.prototype", "new dns.Resolver()");
    m.insert("node:dns/promises.Resolver.prototype", "new dns_promises.Resolver()");
    m.insert("node:dgram.Socket.prototype", "dgram.createSocket(\"udp4\")");
    m.insert("node:http.Server.prototype", "http.createServer(() => {})");
    m.insert("node:http.ClientRequest.prototype", "http.request(\"http://127.0.0.1:1/\")");
    m.insert("node:http.OutgoingMessage.prototype", "new http.OutgoingMessage()");
    m.insert("node:http.Agent.prototype", "new http.Agent()");
    m.insert("node:https.Server.prototype", "https.createServer({}, () => {})");
    m.insert("node:https.Agent.prototype", "new https.Agent()");
    m.insert("node:tls.Server.prototype", "tls.createServer({})");
    m.insert("node:tls.TLSSocket.prototype", "tls.connect(1, \"127.0.0.1\")");
    m.insert("node:stream.Readable.prototype", "new Readable()");
    m.insert("node:stream.Readable.ReadableState.prototype", "new Readable()._readableState");
    m.insert("node:stream.Writable.prototype", "new Writable()");
    m.insert("node:stream.Writable.WritableState.prototype", "new Writable()._writableState");
    m.insert("node:stream.Duplex.prototype", "new Duplex()");
    m.insert("node:stream.Transform.prototype", "new Transform()");
    m.insert("node:stream.PassThrough.prototype", "new PassThrough()");
    m.insert("node:stream.Stream.prototype", "new Stream()");
    m.insert("node:stream/web.ByteLengthQueuingStrategy.prototype", "new stream_web.ByteLengthQueuingStrategy({ highWaterMark: 1 })");
    m.insert("node:stream/web.CountQueuingStrategy.prototype", "new stream_web.CountQueuingStrategy({ highWaterMark: 1 })");
    m.insert("node:stream/web.CompressionStream.prototype", "new stream_web.CompressionStream(\"gzip\")");
    m.insert("node:stream/web.DecompressionStream.prototype", "new stream_web.DecompressionStream(\"gzip\")");
    m.insert("node:stream/web.ReadableStream.prototype", "new stream_web.ReadableStream<Uint8Array>({ pull(c) { c.close(); } })");
    m.insert("node:stream/web.ReadableStreamDefaultReader.prototype", "new stream_web.ReadableStreamDefaultReader(new stream_web.ReadableStream<Uint8Array>({ pull(c) { c.close(); } }))");
    m.insert("node:stream/web.TransformStream.prototype", "new stream_web.TransformStream<Uint8Array, Uint8Array>({ transform(chunk, c) { c.enqueue(chunk); } })");
    m.insert("node:stream/web.WritableStream.prototype", "new stream_web.WritableStream<Uint8Array>({ write(chunk) {} })");
    m.insert("node:stream/web.WritableStreamDefaultWriter.prototype", "new stream_web.WritableStreamDefaultWriter(new stream_web.WritableStream<Uint8Array>({ write(chunk) {} }))");
    m.insert("node:crypto.Hash.prototype", "crypto_.createHash(\"sha256\")");
    m.insert("node:crypto.Hmac.prototype", "crypto_.createHmac(\"sha256\", \"k\")");
    m.insert("node:crypto.Cipheriv.prototype", "crypto_.createCipheriv(\"aes-128-cbc\", new Uint8Array(16), new Uint8Array(16))");
    m.insert("node:crypto.Decipheriv.prototype", "crypto_.createDecipheriv(\"aes-128-cbc\", new Uint8Array(16), new Uint8Array(16))");
    m.insert("node:crypto.KeyObject.prototype", "crypto_.createSecretKey(new Uint8Array(16))");
    m.insert("node:crypto.Sign.prototype", "crypto_.createSign(\"SHA256\")");
    m.insert("node:crypto.Verify.prototype", "crypto_.createVerify(\"SHA256\")");
    m.insert("node:crypto.ECDH.prototype", "crypto_.createECDH(\"prime256v1\")");
    m.insert("node:crypto.DiffieHellman.prototype", "crypto_.createDiffieHellman(64)");
    m.insert("node:crypto.DiffieHellmanGroup.prototype", "crypto_.createDiffieHellmanGroup(\"modp1\")");
    m.insert("node:crypto.Certificate.prototype", "new crypto_.Certificate()");
    m.insert(
        "node:crypto.X509Certificate.prototype",
        "new crypto_.X509Certificate(\"-----BEGIN CERTIFICATE-----\\nMIIBgzCCATWgAwIBAgIUAOKTRr548eWJ5YGJ79j4wicco0QwBQYDK2VwMCgxFDAS\\nBgNVBAMMC2V4YW1wbGUuY29tMRAwDgYDVQQKDAdUZXN0T3JnMB4XDTI2MTIwNzE5\\nNTE0NloXDTM2MTIwNDE5NTE0NlowKDEUMBIGA1UEAwwLZXhhbXBsZS5jb20xEDAO\\nBgNVBAoMB1Rlc3RPcmcwKjAFBgMrZXADIQA8ZlO8JA8M2VaoB0HdR4Wr0FFZ7itU\\n3uBevpFC5shK8KNxMG8wHQYDVR0OBBYEFLqTt/5VZBU8nYtJDWzSkmvsHgUzMA8G\\nA1UdEwEB/wQFMAMBAf8wPQYDVR0RBDYwNIILZXhhbXBsZS5jb22CDCoudGVzdC5s\\nb2NhbIERYWRtaW5AZXhhbXBsZS5jb22HBH8AAAEwBQYDK2VwA0EAUTAhiMAwH+Ez\\n9g90KEGIcKZ/CSEtMXSixWtcjlqHiqFv+IJ6Avl58l3wOdTncl+9zXQgWtAtWmT4\\nUp4VRQ0yBQ==\\n-----END CERTIFICATE-----\")",
    );
    for (c, f) in [
        ("Gzip", "createGzip"),
        ("Gunzip", "createGunzip"),
        ("Deflate", "createDeflate"),
        ("Inflate", "createInflate"),
        ("DeflateRaw", "createDeflateRaw"),
        ("InflateRaw", "createInflateRaw"),
        ("Unzip", "createUnzip"),
        ("BrotliCompress", "createBrotliCompress"),
        ("BrotliDecompress", "createBrotliDecompress"),
        ("ZstdCompress", "createZstdCompress"),
        ("ZstdDecompress", "createZstdDecompress"),
    ] {
        m.insert(leak(format!("node:zlib.{c}.prototype")), leak(format!("zlib.{f}()")));
    }
    m.insert("node:readline.Interface.prototype", "readline.createInterface({ input: process.stdin })");
    m.insert("node:readline.promises.Interface.prototype", "readline_promises.createInterface({ input: process.stdin })");
    m.insert("node:readline.promises.Readline.prototype", "new readline_promises.Readline(process.stdout)");
    m.insert("node:readline/promises.Interface.prototype", "readline_promises.createInterface({ input: process.stdin })");
    m.insert("node:readline/promises.Readline.prototype", "new readline_promises.Readline(process.stdout)");
    m.insert("node:worker_threads.Worker.prototype", "new Worker(\"./w.ts\")");
    m.insert("node:child_process.ChildProcess.prototype", "child_process.spawn(\"true\")");
    m.insert("node:sqlite.DatabaseSync.prototype", "new DatabaseSync(\":memory:\")");
    m.insert("node:worker_threads.MessagePort.prototype", "new MessageChannel().port1");
    m.insert("node:sqlite.StatementSync.prototype", "new sqlite.DatabaseSync(\":memory:\").prepare(\"SELECT 1\")");
    m.insert("node:sqlite.Database.prototype", "new sqlite.Database(\":memory:\")");
    m.insert("node:sqlite.Statement.prototype", "new sqlite.Database(\":memory:\").prepare(\"SELECT 1\")");
    m.insert("node:sqlite.Session.prototype", "new DatabaseSync(\":memory:\").createSession()");
    m.insert("node:async_hooks.AsyncLocalStorage.prototype", "new async_hooks.AsyncLocalStorage<number>()");
    m.insert("node:async_hooks.AsyncResource.prototype", "new AsyncResource(\"x\")");
    m.insert("node:diagnostics_channel.Channel.prototype", "diagnostics_channel.channel(\"x\")");
    m.insert("node:string_decoder.StringDecoder.prototype", "new StringDecoder(\"utf8\")");
    m.insert("node:util.MIMEType.prototype", "new util.MIMEType(\"text/plain\")");
    m.insert("node:assert.AssertionError.prototype", "new assert.AssertionError({ message: \"m\" })");
    m.insert("node:wasi.WASI.prototype", "new WASI({ version: \"preview1\" })");
    // The memory a `.wasm` import exports, `files` putting the module beside
    // the probe and `imports_for` naming it.
    m.insert("WebAssembly.Memory.prototype", "(m.memory)");
    m.insert("WebAssembly.CompileError.prototype", "new WebAssembly.CompileError(\"e\")");
    m.insert("WebAssembly.LinkError.prototype", "new WebAssembly.LinkError(\"e\")");
    m.insert("WebAssembly.RuntimeError.prototype", "new WebAssembly.RuntimeError(\"e\")");
    m.insert("WebAssembly.SuspendError.prototype", "new WebAssembly.SuspendError(\"e\")");
    m.insert("WebAssembly.Exception.prototype", "new WebAssembly.Exception(new WebAssembly.Tag({ parameters: [] }), [])");
    m.insert("WebAssembly.Global.prototype", "new WebAssembly.Global({ value: \"i32\" }, 0)");
    m.insert("WebAssembly.Instance.prototype", "new WebAssembly.Instance(new WebAssembly.Module(new Uint8Array(0)))");
    m.insert("WebAssembly.Module.prototype", "new WebAssembly.Module(new Uint8Array(0))");
    m.insert("WebAssembly.Suspending.prototype", "new WebAssembly.Suspending(() => {})");
    m.insert("WebAssembly.Table.prototype", "new WebAssembly.Table({ initial: 0, element: \"anyfunc\" })");
    m.insert("WebAssembly.Tag.prototype", "new WebAssembly.Tag({ parameters: [] })");
    m.insert("node:ffi.DynamicLibrary.prototype", "new ffi.DynamicLibrary(\"libc.so.6\")");
    m.insert("node:domain.Domain.prototype", "domain.create()");
    m.insert("node:vfs.VirtualFileSystem.prototype", "vfs.create()");
    m.insert("node:vfs.VirtualProvider.prototype", "new vfs.MemoryProvider()");
    m.insert("node:vfs.MemoryProvider.prototype", "new vfs.MemoryProvider()");
    m.insert("node:vfs.RealFSProvider.prototype", "new vfs.RealFSProvider(\"/tmp\")");
    m.insert("node:vfs.ComposableProvider.prototype", "new vfs.ComposableProvider([new vfs.MemoryProvider()])");
    m.insert("node:vfs.ZipProvider.prototype", "new vfs.ZipProvider(new Uint8Array(0))");
    m.insert("node:zlib.ZipBuffer.prototype", "new zlib.ZipBuffer(zlib.createZipArchiveSync([]))");
    m.insert("node:zlib.ZipEntry.prototype", "zlib.ZipEntry.createSync(\"a.txt\", \"hi\")");
    m.insert("node:zlib.ZipFile.prototype", "zlib.ZipFile.openSync(\"a.zip\")");
    m.insert("node:cluster.Worker.prototype", "new cluster.Worker()");
    m
}

/// A member reached only inside a callback: a request and a response exist
/// where a handler runs and nowhere else. The template wraps the probe
/// statement, `{stmt}` marking where it goes, and the receiver is the
/// parameter's name.
pub fn wrapper(surface: &str) -> Option<(&'static str, &'static str)> {
    match surface {
        "node:http.IncomingMessage.prototype" => Some(("http.createServer((req, res) => { {stmt} });", "req")),
        "node:http.ServerResponse.prototype" => Some(("http.createServer((req, res) => { {stmt} });", "res")),
        "node:http2.Http2ServerRequest.prototype" => Some(("http2.createServer((req, res) => { {stmt} });", "req")),
        "node:http2.Http2ServerResponse.prototype" => Some(("http2.createServer((req, res) => { {stmt} });", "res")),
        "ReadableStreamDefaultController.prototype"
        | "node:stream/web.ReadableStreamDefaultController.prototype" => {
            Some(("new ReadableStream<Uint8Array>({ start(c) { {stmt} } });", "c"))
        }
        "WritableStreamDefaultController.prototype"
        | "node:stream/web.WritableStreamDefaultController.prototype" => {
            Some(("new WritableStream<Uint8Array>({ start(c) { {stmt} } });", "c"))
        }
        "TransformStreamDefaultController.prototype"
        | "node:stream/web.TransformStreamDefaultController.prototype" => {
            Some(("new TransformStream<Uint8Array, Uint8Array>({ start(c) { {stmt} } });", "c"))
        }
        _ => None,
    }
}

/// A file the probe directory needs beside the program.
pub fn files(surface: &str) -> &'static [(&'static str, &'static [u8])] {
    if surface.starts_with("node:worker_threads") {
        &[("w.ts", b"export {};\n")]
    } else if surface == "(syntax)" {
        &[("data.json", b"{ \"a\": 1 }\n"), ("m.ts", b"export const m = 1;\n")]
    } else if surface == "WebAssembly.Memory.prototype" {
        // A memory is only ever a module's own, so the receiver is one a
        // module exports: the `tests/wasm/memory` fixture, imported beside
        // the probe the way a program imports one.
        &[
            ("memory.wasm", include_bytes!("../../../../tests/wasm/memory/memory.wasm")),
            ("memory.wasm.d.ts", include_bytes!("../../../../tests/wasm/memory/memory.wasm.d.ts")),
        ]
    } else if surface.starts_with("node:wasi") {
        // `start` and `initialize` take a module imported as a namespace:
        // the `tests/wasm/wasi` command for the first and, since a command
        // has no `_initialize`, the reactor beside it for the second, which
        // was built from a three-line C reactor with
        // `clang -target wasm32-wasip1 -mexec-model=reactor -O2`.
        &[
            ("wasi.wasm", include_bytes!("../../../../tests/wasm/wasi/wasi.wasm")),
            ("wasi.wasm.d.ts", include_bytes!("../../../../tests/wasm/wasi/wasi.wasm.d.ts")),
            ("reactor.wasm", include_bytes!("../../../../tests/wasm/wasi/reactor.wasm")),
            ("reactor.wasm.d.ts", include_bytes!("../../../../tests/wasm/wasi/reactor.wasm.d.ts")),
        ]
    } else {
        &[]
    }
}

const WIDTHS: [&str; 12] = [
    "Int8", "Uint8", "Uint8Clamped", "Int16", "Uint16", "Int32", "Uint32", "Float16", "Float32", "Float64",
    "BigInt64", "BigUint64",
];

/// Plausible arguments, by surface. Round one tries prefixes of these.
pub fn palette(surface: &str) -> Vec<&'static str> {
    let v: &[&str] = match surface {
        "" => &["\"1\""],
        "Object" => &["({ a: 1 })", "\"a\"", "({ b: 2 })"],
        "Object.prototype" => &["\"a\""],
        "Array" => &["[1, 2, 3]"],
        "Array.prototype" => &["1", "2", "3"],
        "String" => &["\"abc\"", "\"def\""],
        "String.prototype" => &["\"b\"", "1", "2"],
        "Number" => &["1", "2"],
        "Number.prototype" => &["2"],
        "Math" => &["1", "2", "3"],
        "JSON" => &["\"1\"", "null", "2"],
        "Map.prototype" => &["\"k\"", "1"],
        "Set.prototype" => &["1", "2"],
        "WeakMap.prototype" => &["({ a: 1 })", "1"],
        "WeakSet.prototype" => &["({ a: 1 })"],
        "Promise" => &["[Promise.resolve(1)]"],
        "Promise.prototype" => &["(v: number) => v"],
        "Date" => &["\"2026-01-01\""],
        "Date.prototype" => &["1", "2", "3"],
        "Reflect" => &["({ a: 1 })", "\"a\"", "1"],
        "Atomics" => &["new Int32Array(4)", "0", "1"],
        "Iterator" => &["[1, 2].values()", "[3, 4].values()"],
        "Iterator.prototype" => &["1", "2"],
        "DataView.prototype" => &["0", "1"],
        "ArrayBuffer.prototype" => &["0", "4"],
        "Error" => &["new Error(\"e\")", "\"e\""],
        "Symbol" => &["\"s\""],
        "Function.prototype" => &["({ a: 1 })", "[1, 2]"],
        "Uint8Array" => &["\"AAAA\""],
        "Uint8Array.prototype" => &["\"AAAA\"", "0", "1"],
        "Temporal.Duration" => &["({ hours: 1 })", "({ minutes: 30 })"],
        "Temporal.Duration.prototype" => &["({ hours: 1 })", "\"hours\""],
        "Temporal.Instant" => &["0", "1"],
        "Temporal.Instant.prototype" => &["Temporal.Instant.fromEpochMilliseconds(1)", "({ hours: 1 })"],
        "Temporal.PlainDate" => &["\"2026-01-01\"", "\"2026-06-01\""],
        "Temporal.PlainDate.prototype" => &["new Temporal.PlainDate(2026, 6, 1)", "({ day: 2 })"],
        "Temporal.PlainTime" => &["\"01:00\"", "\"02:00\""],
        "Temporal.PlainTime.prototype" => &["new Temporal.PlainTime(2, 0, 0)", "({ hour: 3 })"],
        "Temporal.PlainDateTime" => &["\"2026-01-01T00:00\"", "\"2026-06-01T00:00\""],
        "Temporal.PlainDateTime.prototype" => &["new Temporal.PlainDateTime(2026, 6, 1)", "({ day: 2 })"],
        "Temporal.PlainYearMonth" => &["\"2026-01\"", "\"2026-06\""],
        "Temporal.PlainYearMonth.prototype" => &["new Temporal.PlainYearMonth(2026, 6)", "({ day: 1 })"],
        "Temporal.PlainMonthDay" => &["\"01-01\"", "\"06-01\""],
        "Temporal.PlainMonthDay.prototype" => &["new Temporal.PlainMonthDay(6, 1)", "({ year: 2026 })"],
        "Temporal.ZonedDateTime" => &["\"2026-01-01T00:00:00+00:00[UTC]\"", "(new Temporal.PlainDateTime(2026, 1, 1)).toZonedDateTime(\"UTC\")"],
        "Temporal.ZonedDateTime.prototype" => &["(new Temporal.PlainDateTime(2026, 6, 1)).toZonedDateTime(\"UTC\")", "({ day: 2 })"],
        "Intl" | "Intl.NumberFormat" | "Intl.DateTimeFormat" | "Intl.Collator" | "Intl.PluralRules"
        | "Intl.ListFormat" | "Intl.RelativeTimeFormat" | "Intl.Segmenter" | "Intl.Locale"
        | "Intl.DurationFormat" => &["\"en\"", "\"de\""],
        "Intl.NumberFormat.prototype" => &["1234.5", "2000"],
        "Intl.DateTimeFormat.prototype" => &["0", "1000"],
        "Intl.Collator.prototype" => &["\"a\"", "\"b\""],
        "Intl.PluralRules.prototype" => &["1", "2"],
        "Intl.ListFormat.prototype" => &["[\"a\", \"b\"]"],
        "Intl.RelativeTimeFormat.prototype" => &["1", "\"day\""],
        "Intl.DisplayNames" => &["\"en\"", "({ type: \"region\" })"],
        "Intl.DisplayNames.prototype" => &["\"US\""],
        "Intl.Segmenter.prototype" => &["\"a b\""],
        "Intl.DurationFormat.prototype" => &["({ hours: 1 })"],
        "DisposableStack.prototype" => &["({ [Symbol.dispose]() {} })"],
        "AsyncDisposableStack.prototype" => &["({ async [Symbol.asyncDispose]() {} })"],
        // node's modules: paths and names rather than numbers
        "node:fs" | "node:fs/promises" => &["\"a.txt\"", "\"b.txt\"", "\"utf8\""],
        "node:path" | "node:path/posix" | "node:path/win32" => &["\"/a/b\"", "\"c\"", "\"d\""],
        "node:url" => &["\"http://example.com/a\"", "\"http://example.com/\""],
        "node:querystring" => &["\"a=1&b=2\"", "\"&\"", "\"=\""],
        "node:util" => &["\"%s\"", "\"a\""],
        "node:crypto" => &["\"sha256\"", "\"k\""],
        "node:zlib" => &["new Uint8Array(4)"],
        "node:dns" | "node:dns/promises" => &["\"localhost\""],
        "node:net" => &["1", "\"127.0.0.1\""],
        "node:http" => &["\"http://127.0.0.1:1/\""],
        "node:https" => &["\"https://127.0.0.1:1/\""],
        "node:child_process" => &["\"true\"", "[\"a\"]"],
        "node:cluster" => &["({})"],
        "node:cluster.Worker.prototype" => &["\"SIGTERM\""],
        "node:process" | "process" => &["0"],
        "node:events" => &["\"x\"", "() => {}"],
        "node:assert" | "node:assert/strict" => &["1", "1", "\"m\""],
        "node:string_decoder" => &["\"utf8\""],
        "node:buffer" | "Buffer" | "node:buffer.Buffer" => &["\"abc\"", "\"utf8\""],
        "node:buffer.Buffer.prototype" => &["\"utf8\"", "0", "1"],
        "node:timers" => &["() => {}", "1"],
        "node:timers/promises" => &["1", "2"],
        "node:test" => &["\"a test\"", "() => {}"],
        "node:worker_threads" => &["\"./w.ts\""],
        "node:module" => &["\"node:fs\""],
        "node:tty" => &["1"],
        "node:readline" | "node:readline/promises" | "node:readline.promises" => &["{ input: process.stdin }"],
        "node:stream" => &["new stream.Readable()"],
        "node:stream/promises" => &["new stream.Readable()", "new stream.Writable()"],
        "node:stream/consumers" => &["new ReadableStream<Uint8Array>({ pull(c) { c.close(); } })"],
        "node:perf_hooks" | "performance" | "Performance.prototype" => &["\"a\""],
        "node:diagnostics_channel" => &["\"x\"", "() => {}"],
        "node:sqlite" => &["\":memory:\""],
        "node:wasi.WASI.prototype" => &["prog"],
        "node:ffi" => &["null", "({})"],
        "console" => &["\"a\"", "\"b\""],
        "crypto" | "Crypto.prototype" => &["new Uint8Array(4)"],
        "WebAssembly" => &["({ initial: 1 })"],
        "globals" => &["() => {}", "1"],
        "URL" => &["\"http://example.com/\""],
        "URL.prototype" | "TextEncoder.prototype" => &["\"a\""],
        "URLSearchParams.prototype" | "Headers.prototype" | "FormData.prototype" => &["\"a\"", "\"1\""],
        "Response" => &["\"x\""],
        "Blob.prototype" => &["0", "1"],
        "TextDecoder.prototype" => &["new Uint8Array(4)"],
        "AbortSignal" => &["\"x\""],
        "EventTarget.prototype" | "node:events.EventEmitter.prototype" => &["\"x\"", "() => {}"],
        "node:net.Socket.prototype" | "node:stream.Readable.prototype" => &["\"a\""],
        _ if surface.starts_with("node:") => &["\"a\"", "\"b\"", "1"],
        _ if surface.ends_with(".prototype") || surface.contains('.') => &["1", "2", "3"],
        _ => &["1", "2", "3"],
    };
    let mut out: Vec<&'static str> = v.to_vec();
    if WIDTHS.iter().any(|w| surface == format!("{w}Array")) {
        out = vec!["[1, 2, 3]", "1"];
    } else if WIDTHS.iter().any(|w| surface == format!("{w}Array.prototype")) && surface != "Uint8Array.prototype" {
        out = vec!["0", "1", "2"];
    }
    out
}

/// The members whose argument no palette can guess and no error message
/// names: `Iterator.zip` reads its sources off the argument as written, and
/// Temporal's members take a value of the receiver's type or a fields object.
pub fn exact(surface: &str, name: &str) -> Option<Vec<&'static str>> {
    let duration = "({ hours: 1 })";
    let round = "({ smallestUnit: \"seconds\" })";
    let fields = |s: &str| -> Option<&'static str> {
        Some(match s {
            "Temporal.Instant" => "({ hours: 1 })",
            "Temporal.PlainDate" => "({ day: 2 })",
            "Temporal.PlainTime" => "({ hour: 2 })",
            "Temporal.PlainDateTime" => "({ day: 2 })",
            "Temporal.PlainYearMonth" => "({ month: 2 })",
            "Temporal.PlainMonthDay" => "({ day: 2 })",
            "Temporal.Duration" => "({ hours: 2 })",
            "Temporal.ZonedDateTime" => "({ day: 2 })",
            _ => return None,
        })
    };
    match (surface, name) {
        ("Iterator", "zip") => return Some(vec!["[[1, 2], [\"a\", \"b\"]]"]),
        ("node:wasi.WASI.prototype", "initialize") => return Some(vec!["reactor"]),
        ("AbortSignal", "any") => return Some(vec!["[new AbortController().signal]"]),
        ("AbortSignal", "abort") => return Some(vec!["new Error(\"x\")"]),
        ("Object", "is") => return Some(vec!["1", "2"]),
        ("Object", "defineProperties") => return Some(vec!["{}", "{ a: { value: 1 } }"]),
        ("Object", "fromEntries") => return Some(vec!["[[\"a\", 1]]"]),
        ("Object", "groupBy") => return Some(vec!["[1, 2]", "(x: number) => x > 1 ? \"hi\" : \"lo\""]),
        ("Map", "groupBy") => return Some(vec!["[1, 2]", "(x: number) => x > 1"]),
        ("String", "raw") => return Some(vec!["({ raw: [\"a\", \"b\"] })", "1"]),
        ("String.prototype", "replace") | ("String.prototype", "replaceAll") => return Some(vec!["\"b\"", "\"x\""]),
        ("Symbol", "keyFor") => return Some(vec!["Symbol.for(\"a\")"]),
        ("Promise", "withResolvers") => return Some(vec![]),
        ("Promise", "allKeyed") | ("Promise", "allSettledKeyed") => return Some(vec!["({ a: Promise.resolve(1) })"]),
        ("Promise.prototype", "finally") => return Some(vec!["() => {}"]),
        ("Reflect", "apply") => return Some(vec!["(x: number) => x", "null", "[1]"]),
        ("Reflect", "construct") => return Some(vec!["Error", "[\"e\"]"]),
        ("Reflect", "deleteProperty") => return Some(vec!["({ a: 1 } as Record<string, number>)", "\"a\""]),
        ("AsyncDisposableStack.prototype", "defer") => return Some(vec!["async () => {}"]),
        ("Temporal.PlainDate.prototype", "toZonedDateTime") => return Some(vec!["\"UTC\""]),
        ("Temporal.ZonedDateTime.prototype", "getTimeZoneTransition") => return Some(vec!["\"next\""]),
        ("Iterator", "zipKeyed") => return Some(vec!["({ n: [1, 2], s: [\"a\", \"b\"] })"]),
        ("Temporal.Duration.prototype", "total") => return Some(vec!["\"hours\""]),
        ("Temporal.Instant", "from") => return Some(vec!["\"2026-01-01T00:00:00Z\""]),
        ("Temporal.PlainYearMonth.prototype", "toPlainDate") => return Some(vec!["({ day: 1 })"]),
        ("Temporal.PlainMonthDay.prototype", "toPlainDate") => return Some(vec!["({ year: 2026 })"]),
        ("Temporal.PlainDateTime.prototype", "withPlainTime") => return Some(vec!["({ hour: 2 })"]),
        ("node:path", "format") | ("node:path.win32", "format") => return Some(vec!["({ dir: \"/a\", base: \"b\" })"]),
        ("node:util", "deprecate") => return Some(vec!["() => {}", "\"msg\""]),
        ("node:util", "markPromiseAsHandled") => return Some(vec!["Promise.resolve(1)"]),
        ("node:util", "debounce") => return Some(vec!["() => {}", "10"]),
        ("node:util", "throttle") => return Some(vec!["() => {}", "1", "10"]),
        ("node:util", "formatWithOptions") => return Some(vec!["({ colors: false })", "\"%s\"", "\"a\""]),
        ("node:util", "convertProcessSignalToExitCode") => return Some(vec!["\"SIGINT\""]),
        ("node:util", "diff") => return Some(vec!["\"abc\"", "\"axc\""]),
        ("node:async_hooks", "createHook") => return Some(vec!["({})"]),
        ("node:diagnostics_channel.Channel.prototype", "bindStore") => return Some(vec!["new AsyncLocalStorage<object>()"]),
        ("node:diagnostics_channel.Channel.prototype", "unbindStore") => return Some(vec!["new AsyncLocalStorage<object>()"]),
        ("node:diagnostics_channel.Channel.prototype", "runStores") => return Some(vec!["({})", "() => 1"]),
        ("node:diagnostics_channel.Channel.prototype", "withStoreScope") => return Some(vec!["({})"]),
        ("node:diagnostics_channel.BoundedChannel.prototype", "subscribe")
        | ("node:diagnostics_channel.BoundedChannel.prototype", "unsubscribe") => return Some(vec!["({ start: () => {} })"]),
        ("node:diagnostics_channel.BoundedChannel.prototype", "run") => return Some(vec!["({})", "() => 1"]),
        ("node:diagnostics_channel.BoundedChannel.prototype", "withScope") => return Some(vec!["({})"]),
        ("node:events", "addAbortListener") => return Some(vec!["new AbortController().signal", "() => {}"]),
        ("node:events", "getEventListeners") | ("node:events", "listenerCount") | ("node:events", "on") | ("node:events", "once") => return Some(vec!["new events.EventEmitter()", "\"x\""]),
        ("node:events", "getMaxListeners") | ("node:events", "init") => return Some(vec!["new events.EventEmitter()"]),
        ("node:assert", "match") | ("node:assert", "doesNotMatch") | ("node:assert/strict", "match") | ("node:assert/strict", "doesNotMatch") | ("node:assert.Assert.prototype", "match") | ("node:assert.Assert.prototype", "doesNotMatch") => return Some(vec!["\"abc\"", "/a/"]),
        ("node:assert.Assert.prototype", "throws") | ("node:assert.Assert.prototype", "doesNotThrow") => return Some(vec!["() => {}"]),
        ("node:assert.Assert.prototype", "rejects") | ("node:assert.Assert.prototype", "doesNotReject") => return Some(vec!["async () => {}"]),
        ("node:timers", "clearTimeout") => return Some(vec!["setTimeout(() => {}, 1)"]),
        ("node:timers", "clearInterval") => return Some(vec!["setInterval(() => {}, 1)"]),
        ("node:timers", "clearImmediate") => return Some(vec!["setImmediate(() => {})"]),
        ("node:buffer.Buffer", "compare") => return Some(vec!["Buffer.alloc(1)", "Buffer.alloc(1)"]),
        ("node:buffer.Buffer", "copyBytesFrom") => return Some(vec!["new Uint8Array(4)"]),
        ("node:buffer.Buffer", "stringLength") => return Some(vec!["new Uint8Array(4)"]),
        ("node:buffer.Buffer.prototype", "compare") | ("node:buffer.Buffer.prototype", "equals") | ("node:buffer.Buffer.prototype", "copy") => return Some(vec!["Buffer.alloc(1)"]),
        ("node:buffer", "Blob") => return Some(vec!["[\"a\"]"]),
        ("node:buffer", "File") => return Some(vec!["[\"a\"]", "\"a.txt\""]),
        ("node:buffer", "transcode") => return Some(vec!["Buffer.from(\"a\")", "\"utf8\"", "\"latin1\""]),
        ("node:crypto", "getRandomValues") => return Some(vec!["new Uint8Array(4)"]),
        ("node:crypto", "createCipheriv") | ("node:crypto", "createDecipheriv") => return Some(vec!["\"aes-128-cbc\"", "new Uint8Array(16)", "new Uint8Array(16)"]),
        ("node:crypto", "createMac") => return Some(vec!["\"hmac\"", "new Uint8Array(16)", "({ digest: \"sha256\" })"]),
        ("node:crypto", "generateKeyPair") => return Some(vec!["\"ed25519\"", "() => {}"]),
        ("node:crypto", "publicEncrypt") | ("node:crypto", "publicDecrypt") => return Some(vec!["crypto_.generateKeyPairSync(\"rsa\", { modulusLength: 2048 }).publicKey", "new Uint8Array(4)"]),
        ("node:crypto", "privateDecrypt") | ("node:crypto", "privateEncrypt") => return Some(vec!["crypto_.generateKeyPairSync(\"rsa\", { modulusLength: 2048 }).privateKey", "new Uint8Array(4)"]),
        ("node:crypto", "setFips") => return Some(vec!["false"]),
        ("node:crypto", "generateX509CertificateSync") => return Some(vec!["({ publicKey: crypto_.generateKeyPairSync(\"ed25519\").publicKey, subject: [{ name: \"CN\", value: \"a\" }], serialNumber: 1n, notBefore: 0, notAfter: 1000, signature: { key: crypto_.generateKeyPairSync(\"ed25519\").privateKey } })"]),
        ("node:crypto", "generateX509Certificate") => return Some(vec!["({ publicKey: crypto_.generateKeyPairSync(\"ed25519\").publicKey, subject: [{ name: \"CN\", value: \"a\" }], serialNumber: 1n, notBefore: 0, notAfter: 1000, signature: { key: crypto_.generateKeyPairSync(\"ed25519\").privateKey } })", "() => {}"]),
        ("node:crypto", "generateKeyPairSync") => return Some(vec!["\"ed25519\""]),
        ("node:crypto", "pbkdf2Sync") => return Some(vec!["\"pw\"", "new Uint8Array(8)", "1", "16", "\"sha256\""]),
        ("node:crypto", "pbkdf2") => return Some(vec!["\"pw\"", "\"salt\"", "1", "16", "\"sha256\"", "() => {}"]),
        ("node:crypto", "hkdfSync") => return Some(vec!["\"sha256\"", "\"k\"", "\"s\"", "\"i\"", "16"]),
        ("node:crypto", "hkdf") => return Some(vec!["\"sha256\"", "\"k\"", "\"s\"", "\"i\"", "16", "() => {}"]),
        ("node:crypto", "randomFillSync") => return Some(vec!["new Uint8Array(4)"]),
        ("node:crypto", "randomFill") => return Some(vec!["new Uint8Array(4)", "() => {}"]),
        ("node:crypto", "generateKeySync") => return Some(vec!["\"aes\"", "({ length: 128 })"]),
        ("node:crypto", "generateKey") => return Some(vec!["\"aes\"", "({ length: 128 })", "() => {}"]),
        ("node:crypto", "getCipherInfo") => return Some(vec!["\"aes-256-gcm\""]),
        ("node:crypto.Cipheriv.prototype", "update") | ("node:crypto.Cipheriv.prototype", "setAAD")
        | ("node:crypto.Decipheriv.prototype", "update") | ("node:crypto.Decipheriv.prototype", "setAAD")
        | ("node:crypto.Decipheriv.prototype", "setAuthTag") => return Some(vec!["new Uint8Array(16)"]),
        ("node:crypto.Cipheriv.prototype", "setAutoPadding") | ("node:crypto.Decipheriv.prototype", "setAutoPadding") => return Some(vec!["false"]),
        ("Atomics", "waitAsync") => return Some(vec!["new Int32Array(new SharedArrayBuffer(4))", "0", "0", "0"]),
        ("node:crypto", "scryptSync") => return Some(vec!["\"pw\"", "\"salt\"", "16"]),
        ("node:crypto", "scrypt") => return Some(vec!["\"pw\"", "\"salt\"", "16", "() => {}"]),
        ("node:crypto", "argon2Sync") => return Some(vec!["\"argon2id\"", "({ message: \"p\", nonce: \"12345678\", parallelism: 1, tagLength: 32, memory: 64, passes: 1 })"]),
        ("node:crypto", "argon2") => return Some(vec!["\"argon2id\"", "({ message: \"p\", nonce: \"12345678\", parallelism: 1, tagLength: 32, memory: 64, passes: 1 })", "() => {}"]),
        ("node:crypto", "parsePKCS12") => return Some(vec!["new Uint8Array(4)"]),
        ("node:crypto", "encapsulate") => return Some(vec!["crypto_.generateKeyPairSync(\"x25519\").publicKey"]),
        ("node:crypto", "decapsulate") => return Some(vec!["crypto_.generateKeyPairSync(\"x25519\").privateKey", "new Uint8Array(32)"]),
        ("node:crypto", "sign") => return Some(vec!["\"sha256\"", "\"hi\"", "crypto_.generateKeyPairSync(\"ed25519\").privateKey"]),
        ("node:crypto", "verify") => return Some(vec!["\"sha256\"", "\"hi\"", "crypto_.generateKeyPairSync(\"ed25519\").publicKey", "new Uint8Array(64)"]),
        ("node:crypto", "diffieHellman") => return Some(vec!["({ privateKey: crypto_.generateKeyPairSync(\"x25519\").privateKey, publicKey: crypto_.generateKeyPairSync(\"x25519\").publicKey })"]),
        ("node:crypto", "checkPrimeSync") => return Some(vec!["17n"]),
        ("node:crypto", "checkPrime") => return Some(vec!["17n", "() => {}"]),
        ("node:crypto", "generatePrimeSync") => return Some(vec!["16"]),
        ("node:crypto", "generatePrime") => return Some(vec!["16", "() => {}"]),
        ("node:crypto", "createSign") | ("node:crypto", "createVerify") => return Some(vec!["\"sha256\""]),
        ("node:crypto", "createDiffieHellman") => return Some(vec!["64"]),
        ("node:crypto", "createDiffieHellmanGroup") | ("node:crypto", "getDiffieHellman") => return Some(vec!["\"modp1\""]),
        ("node:crypto", "createECDH") => return Some(vec!["\"prime256v1\""]),
        ("node:crypto.ECDH", "convertKey") => return Some(vec!["new Uint8Array(65)", "\"prime256v1\""]),
        ("node:crypto.ECDH.prototype", "computeSecret") | ("node:crypto.ECDH.prototype", "setPrivateKey") | ("node:crypto.ECDH.prototype", "setPublicKey") => return Some(vec!["new Uint8Array(32)"]),
        ("node:crypto.DiffieHellman.prototype", "computeSecret") | ("node:crypto.DiffieHellman.prototype", "setPrivateKey") | ("node:crypto.DiffieHellman.prototype", "setPublicKey")
        | ("node:crypto.DiffieHellmanGroup.prototype", "computeSecret") => return Some(vec!["new Uint8Array(8)"]),
        ("node:crypto.Sign.prototype", "update") | ("node:crypto.Verify.prototype", "update") => return Some(vec!["\"hi\""]),
        ("node:crypto.Sign.prototype", "sign") => return Some(vec!["crypto_.generateKeyPairSync(\"ed25519\").privateKey"]),
        ("node:crypto.Verify.prototype", "verify") => return Some(vec!["crypto_.generateKeyPairSync(\"ed25519\").publicKey", "new Uint8Array(64)"]),
        ("node:crypto.KeyObject", "from") => return Some(vec!["crypto_.createSecretKey(new Uint8Array(16)).toCryptoKey()"]),
        ("node:crypto.KeyObject.prototype", "equals") => return Some(vec!["crypto_.createSecretKey(new Uint8Array(16))"]),
        ("node:crypto.X509Certificate.prototype", "checkEmail") | ("node:crypto.X509Certificate.prototype", "checkHost") | ("node:crypto.X509Certificate.prototype", "checkIP") => return Some(vec!["\"example.com\""]),
        ("node:crypto.X509Certificate.prototype", "checkPrivateKey") => return Some(vec!["crypto_.generateKeyPairSync(\"ed25519\").privateKey"]),
        ("node:crypto.X509Certificate.prototype", "verify") => return Some(vec!["crypto_.generateKeyPairSync(\"ed25519\").publicKey"]),
        ("node:crypto.X509Certificate.prototype", "checkIssued") => return Some(vec!["new crypto_.X509Certificate(\"-----BEGIN CERTIFICATE-----\\nMIIBgzCCATWgAwIBAgIUAOKTRr548eWJ5YGJ79j4wicco0QwBQYDK2VwMCgxFDAS\\nBgNVBAMMC2V4YW1wbGUuY29tMRAwDgYDVQQKDAdUZXN0T3JnMB4XDTI2MTIwNzE5\\nNTE0NloXDTM2MTIwNDE5NTE0NlowKDEUMBIGA1UEAwwLZXhhbXBsZS5jb20xEDAO\\nBgNVBAoMB1Rlc3RPcmcwKjAFBgMrZXADIQA8ZlO8JA8M2VaoB0HdR4Wr0FFZ7itU\\n3uBevpFC5shK8KNxMG8wHQYDVR0OBBYEFLqTt/5VZBU8nYtJDWzSkmvsHgUzMA8G\\nA1UdEwEB/wQFMAMBAf8wPQYDVR0RBDYwNIILZXhhbXBsZS5jb22CDCoudGVzdC5s\\nb2NhbIERYWRtaW5AZXhhbXBsZS5jb22HBH8AAAEwBQYDK2VwA0EAUTAhiMAwH+Ez\\n9g90KEGIcKZ/CSEtMXSixWtcjlqHiqFv+IJ6Avl58l3wOdTncl+9zXQgWtAtWmT4\\nUp4VRQ0yBQ==\\n-----END CERTIFICATE-----\")"]),
        ("node:ffi", "dlclose") => return Some(vec!["new ffi.DynamicLibrary(\"libc.so.6\")"]),
        ("node:ffi", "dlsym") => return Some(vec!["new ffi.DynamicLibrary(\"libc.so.6\")", "\"strlen\""]),
        ("node:ffi", "getInt8") | ("node:ffi", "getUint8") | ("node:ffi", "getInt16") | ("node:ffi", "getUint16")
        | ("node:ffi", "getInt32") | ("node:ffi", "getUint32") | ("node:ffi", "getInt64") | ("node:ffi", "getUint64")
        | ("node:ffi", "getFloat32") | ("node:ffi", "getFloat64") | ("node:ffi", "toArrayBuffer") | ("node:ffi", "toBuffer") => return Some(vec!["0n", "0"]),
        ("node:ffi", "toString") => return Some(vec!["0n"]),
        ("node:ffi", "setInt8") | ("node:ffi", "setUint8") | ("node:ffi", "setInt16") | ("node:ffi", "setUint16")
        | ("node:ffi", "setInt32") | ("node:ffi", "setUint32") | ("node:ffi", "setFloat32") | ("node:ffi", "setFloat64") => return Some(vec!["0n", "0", "1"]),
        ("node:ffi", "setInt64") | ("node:ffi", "setUint64") => return Some(vec!["0n", "0", "1n"]),
        ("node:ffi", "exportArrayBuffer") => return Some(vec!["new ArrayBuffer(4)", "0n", "4"]),
        ("node:ffi", "exportArrayBufferView") => return Some(vec!["new Uint8Array(4)", "0n", "4"]),
        ("node:ffi", "exportBuffer") => return Some(vec!["Buffer.alloc(4)", "0n", "4"]),
        ("node:ffi", "exportString") => return Some(vec!["\"a\"", "0n", "4"]),
        ("node:ffi.DynamicLibrary.prototype", "getFunctions") => return Some(vec!["{ abs: { arguments: [\"int32\"], return: \"int32\" } }"]),
        ("node:ffi.DynamicLibrary.prototype", "getFunction") => return Some(vec!["\"abs\"", "{ arguments: [\"int32\"], return: \"int32\" }"]),
        ("node:ffi.DynamicLibrary.prototype", "getSymbol") => return Some(vec!["\"strlen\""]),
        ("node:ffi.DynamicLibrary.prototype", "registerCallback") => return Some(vec!["() => {}", "{ arguments: [], return: \"void\" }"]),
        ("node:ffi.DynamicLibrary.prototype", "unregisterCallback")
        | ("node:ffi.DynamicLibrary.prototype", "refCallback")
        | ("node:ffi.DynamicLibrary.prototype", "unrefCallback") => return Some(vec!["0n"]),
        ("node:process", "setUncaughtExceptionCaptureCallback") => return Some(vec!["() => {}"]),
        ("node:dns", "lookup") => return Some(vec!["\"localhost\"", "() => {}"]),
        ("node:dns", "lookupService") => return Some(vec!["\"127.0.0.1\"", "80", "() => {}"]),
        ("node:dns/promises", "lookupService") => return Some(vec!["\"127.0.0.1\"", "80"]),
        ("node:sqlite", "backup") => return Some(vec!["new sqlite.DatabaseSync(\":memory:\")", "\":memory:\""]),
        ("node:sqlite.StatementSync.prototype", "stat") | ("node:sqlite.Statement.prototype", "stat") => return Some(vec!["\"run\""]),
        ("node:sqlite.DatabaseSync.prototype", "function") | ("node:sqlite.Database.prototype", "function") => return Some(vec!["\"f\"", "(x: number) => x"]),
        ("node:sqlite.DatabaseSync.prototype", "aggregate") | ("node:sqlite.Database.prototype", "aggregate") => return Some(vec!["\"g\"", "{ start: 0, step: (acc: number, x: number) => acc + x }"]),
        ("node:sqlite.DatabaseSync.prototype", "setAuthorizer") | ("node:sqlite.Database.prototype", "setAuthorizer") => return Some(vec!["(_a: number, _b: string | null, _c: string | null, _d: string | null, _e: string | null) => 0"]),
        ("node:sqlite.DatabaseSync.prototype", "applyChangeset") | ("node:sqlite.Database.prototype", "applyChangeset")
        | ("node:sqlite.DatabaseSync.prototype", "deserialize") | ("node:sqlite.Database.prototype", "deserialize") => return Some(vec!["new Uint8Array(4)"]),
        ("node:worker_threads", "isMarkedAsUntransferable") | ("node:worker_threads", "markAsUntransferable") | ("node:worker_threads", "markAsUncloneable") => return Some(vec!["({})"]),
        ("node:worker_threads", "receiveMessageOnPort") => return Some(vec!["new MessageChannel().port1"]),
        ("node:http", "IncomingMessage") => return Some(vec!["null"]),
        ("node:http", "ServerResponse") => return Some(vec!["new http.IncomingMessage(null)"]),
        ("node:http", "WebSocket") => return Some(vec!["\"ws://127.0.0.1:1/\""]),
        ("node:http", "CloseEvent") | ("node:http", "MessageEvent") => return Some(vec!["\"x\""]),
        ("node:http", "websocketMask") => return Some(vec!["new Uint8Array(4)", "new Uint8Array(4)", "new Uint8Array(4)", "0", "4"]),
        ("node:http", "websocketUnmask") => return Some(vec!["new Uint8Array(4)", "new Uint8Array(4)"]),
        ("node:http.Agent.prototype", "createConnection") | ("node:https.Agent.prototype", "createConnection") => return Some(vec!["({ host: \"127.0.0.1\", port: 80 })"]),
        ("node:http.Agent.prototype", "addRequest") | ("node:https.Agent.prototype", "addRequest") => return Some(vec!["http.request(\"http://127.0.0.1:1/\")", "({ host: \"127.0.0.1\", port: 80 })"]),
        ("node:http.Agent.prototype", "createSocket") => return Some(vec!["http.request(\"http://127.0.0.1:1/\")", "({ host: \"127.0.0.1\", port: 80 })", "() => {}"]),
        ("node:http.Agent.prototype", "keepSocketAlive") | ("node:https.Agent.prototype", "keepSocketAlive") => return Some(vec!["new net.Socket()"]),
        ("node:http.Agent.prototype", "reuseSocket") => return Some(vec!["new net.Socket()", "http.request(\"http://127.0.0.1:1/\")"]),
        ("node:http.Agent.prototype", "removeSocket") => return Some(vec!["new net.Socket()", "({ host: \"127.0.0.1\", port: 80 })"]),
        ("node:http.OutgoingMessage.prototype", "addTrailers") => return Some(vec!["({ \"x-a\": \"1\" })"]),
        ("node:http.OutgoingMessage.prototype", "setHeaders")
        | ("node:http2.Http2ServerResponse.prototype", "setHeaders") => return Some(vec!["new Headers()"]),
        ("node:http.OutgoingMessage.prototype", "pipe") => return Some(vec!["new WritableStream<Uint8Array>({ write() {} })"]),
        ("node:http.ServerResponse.prototype", "assignSocket") | ("node:http.ServerResponse.prototype", "detachSocket")
        | ("node:http.ClientRequest.prototype", "onSocket") => return Some(vec!["new net.Socket()"]),
        ("node:http2", "performServerHandshake") => return Some(vec!["new net.Socket()"]),
        ("node:http2.Http2ServerResponse.prototype", "setTrailer") => return Some(vec!["\"x-a\"", "\"1\""]),
        ("node:http2.Http2ServerResponse.prototype", "writeInformation") => return Some(vec!["102"]),
        ("node:http2.Http2ServerResponse.prototype", "createPushResponse") => return Some(vec!["({ \":path\": \"/a\" })", "() => {}"]),
        ("node:tls", "checkServerIdentity") => return Some(vec!["\"example.com\"", "({ subject: { CN: \"example.com\" } })"]),
        ("node:tls", "convertALPNProtocols") => return Some(vec!["[\"h2\"]", "({ ALPNProtocols: Buffer.alloc(0) })"]),
        ("node:tls", "connect") => return Some(vec!["({ host: \"127.0.0.1\", port: 443 })"]),
        ("node:tls.Server.prototype", "addContext") => return Some(vec!["\"example.com\"", "({})"]),
        ("node:tls.Server.prototype", "setSecureContext") => return Some(vec!["({})"]),
        ("node:tls.Server.prototype", "setTicketKeys") => return Some(vec!["Buffer.alloc(48)"]),
        ("node:tls.TLSSocket.prototype", "renegotiate") => return Some(vec!["({})", "() => {}"]),
        ("node:tls.TLSSocket.prototype", "setKeyCert") => return Some(vec!["({})"]),
        ("node:readline", "createInterface") | ("node:readline/promises", "createInterface") | ("node:readline.promises", "createInterface") => return Some(vec!["{ input: process.stdin }"]),
        ("node:child_process.ChildProcess.prototype", "spawn") => return Some(vec!["({ file: \"/bin/true\" })"]),
        ("node:fs", "exists") | ("node:fs", "glob") | ("node:fs", "open") => return Some(vec!["\"a.txt\"", "() => {}"]),
        ("node:fs", "mkstemp") => return Some(vec!["\"a\"", "() => {}"]),
        ("node:fs", "fdatasync") | ("node:fs", "fsync") => return Some(vec!["0", "() => {}"]),
        ("node:fs", "chmod") | ("node:fs", "lchmod") => return Some(vec!["\"a.txt\"", "0o644", "() => {}"]),
        ("node:fs", "chown") | ("node:fs", "lchown") => return Some(vec!["\"a.txt\"", "0", "0", "() => {}"]),
        ("node:fs", "fchmod") => return Some(vec!["0", "0o644", "() => {}"]),
        ("node:fs", "fchmodSync") => return Some(vec!["0", "0o644"]),
        ("node:fs", "fchown") => return Some(vec!["0", "0", "0", "() => {}"]),
        ("node:fs", "fchownSync") => return Some(vec!["0", "0", "0"]),
        ("node:fs", "fstat") => return Some(vec!["0", "() => {}"]),
        ("node:fs", "ftruncate") => return Some(vec!["0", "0", "() => {}"]),
        ("node:fs", "futimes") => return Some(vec!["0", "0", "0", "() => {}"]),
        ("node:fs", "lutimes") | ("node:fs", "utimes") => return Some(vec!["\"a.txt\"", "0", "0", "() => {}"]),
        ("node:fs", "truncate") => return Some(vec!["\"a.txt\"", "0", "() => {}"]),
        ("node:fs", "opendir") | ("node:fs", "statfs") => return Some(vec!["\".\"", "() => {}"]),
        ("node:fs", "read") | ("node:fs", "write") => return Some(vec!["0", "Buffer.alloc(4)", "0", "4", "0", "() => {}"]),
        ("node:fs", "readSync") | ("node:fs", "writeSync") => return Some(vec!["0", "Buffer.alloc(4)", "0", "4", "0"]),
        ("node:fs", "readv") | ("node:fs", "writev") => return Some(vec!["0", "[Buffer.alloc(4)]", "() => {}"]),
        ("node:fs", "readvSync") | ("node:fs", "writevSync") => return Some(vec!["0", "[Buffer.alloc(4)]"]),
        ("node:readline", "cursorTo") => return Some(vec!["process.stdout", "0", "0"]),
        ("node:readline", "moveCursor") => return Some(vec!["process.stdout", "1", "0"]),
        ("node:readline", "clearLine") => return Some(vec!["process.stdout", "0"]),
        ("node:readline", "clearScreenDown") => return Some(vec!["process.stdout"]),
        ("node:readline.promises.Readline.prototype", "clearLine") | ("node:readline/promises.Readline.prototype", "clearLine") => return Some(vec!["0"]),
        ("node:readline.promises.Readline.prototype", "cursorTo") | ("node:readline/promises.Readline.prototype", "cursorTo") => return Some(vec!["0", "0"]),
        ("node:readline.promises.Readline.prototype", "moveCursor") | ("node:readline/promises.Readline.prototype", "moveCursor") => return Some(vec!["1", "0"]),
        ("node:stream", "setDefaultHighWaterMark") => return Some(vec!["false", "16384"]),
        ("node:stream", "addAbortSignal") => return Some(vec!["new AbortController().signal", "new stream.Readable()"]),
        ("node:stream", "finished") => return Some(vec!["new stream.Readable()", "() => {}"]),
        ("node:stream", "isDestroyed") | ("node:stream", "isDisturbed") | ("node:stream", "isErrored")
        | ("node:stream", "isReadable") | ("node:stream", "isWritable") | ("node:stream", "destroy") => return Some(vec!["new stream.Readable()"]),
        ("node:stream", "compose") => return Some(vec!["new stream.Readable()", "new stream.PassThrough()"]),
        ("node:stream", "pipeline") => return Some(vec!["new stream.Readable()", "new stream.Writable()", "() => {}"]),
        ("node:stream/promises", "finished") => return Some(vec!["new stream.Readable()"]),
        ("node:stream.Readable", "from") => return Some(vec!["[1, 2]"]),
        ("node:stream.Readable", "toWeb") | ("node:stream.Readable", "wrap") => return Some(vec!["new stream.Readable()"]),
        ("node:stream.Readable", "fromWeb") => return Some(vec!["new ReadableStream<Uint8Array>({ pull(c) { c.close(); } })"]),
        ("node:stream.Writable", "toWeb") => return Some(vec!["new stream.Writable()"]),
        ("node:stream.Writable", "fromWeb") => return Some(vec!["new WritableStream<Uint8Array>({ write() {} })"]),
        ("node:stream.Writable", "writeKnownBuffer") => return Some(vec!["new Writable()", "Buffer.alloc(4)"]),
        ("node:stream.Duplex", "toWeb") => return Some(vec!["new stream.Duplex()"]),
        ("node:stream.Duplex", "fromWeb") => return Some(vec!["({ readable: new ReadableStream<Uint8Array>({ pull(c) { c.close(); } }), writable: new WritableStream<Uint8Array>({ write() {} }) })"]),
        ("node:stream.Readable.prototype", "pipe") | ("node:stream.Writable.prototype", "pipe") | ("node:stream.Stream.prototype", "pipe") => return Some(vec!["new stream.Writable()"]),
        ("node:stream.Readable.prototype", "setEncoding") | ("node:stream.Writable.prototype", "setDefaultEncoding") | ("node:stream.Duplex.prototype", "setDefaultEncoding") => return Some(vec!["\"utf8\""]),
        ("node:stream.Readable.prototype", "wrap") => return Some(vec!["new stream.Readable()"]),
        ("node:stream.Readable.prototype", "map") | ("node:stream.Readable.prototype", "forEach") => return Some(vec!["(x: unknown) => x"]),
        ("node:stream.Readable.prototype", "filter") | ("node:stream.Readable.prototype", "some") | ("node:stream.Readable.prototype", "every") | ("node:stream.Readable.prototype", "find") => return Some(vec!["(_x: unknown) => true"]),
        ("node:stream.Readable.prototype", "flatMap") => return Some(vec!["(x: unknown) => [x]"]),
        ("node:stream.Readable.prototype", "reduce") => return Some(vec!["(a: number, _b: unknown) => a", "0"]),
        ("node:stream.Readable.prototype", "take") | ("node:stream.Readable.prototype", "drop") => return Some(vec!["1"]),
        ("node:stream.Readable.prototype", "compose") => return Some(vec!["new stream.PassThrough()"]),
        ("ByteLengthQueuingStrategy.prototype", "size") => return Some(vec!["new Uint8Array(4)"]),
        ("PerformanceObserver.prototype", "observe") => return Some(vec!["({ entryTypes: [\"mark\"] })"]),
        ("SubtleCrypto.prototype", "digest") => return Some(vec!["\"SHA-256\"", "new Uint8Array(4)"]),
        ("SubtleCrypto.prototype", "generateKey") => return Some(vec!["{ name: \"AES-GCM\", length: 256 }", "true", "[\"encrypt\", \"decrypt\"]"]),
        ("SubtleCrypto.prototype", "importKey") => return Some(vec!["\"raw\"", "new Uint8Array(16)", "{ name: \"AES-GCM\" }", "true", "[\"encrypt\"]"]),
        ("SubtleCrypto.prototype", "exportKey") => return Some(vec!["\"raw\"", "await crypto.subtle.generateKey({ name: \"AES-GCM\", length: 256 }, true, [\"encrypt\"])"]),
        ("SubtleCrypto.prototype", "encrypt") | ("SubtleCrypto.prototype", "decrypt") => return Some(vec!["{ name: \"AES-GCM\", iv: new Uint8Array(12) }", "await crypto.subtle.generateKey({ name: \"AES-GCM\", length: 256 }, true, [\"encrypt\", \"decrypt\"])", "new Uint8Array(4)"]),
        ("SubtleCrypto.prototype", "sign") => return Some(vec!["\"HMAC\"", "await crypto.subtle.generateKey({ name: \"HMAC\", hash: \"SHA-256\" }, true, [\"sign\"])", "new Uint8Array(4)"]),
        ("SubtleCrypto.prototype", "verify") => return Some(vec!["\"HMAC\"", "await crypto.subtle.generateKey({ name: \"HMAC\", hash: \"SHA-256\" }, true, [\"verify\"])", "new Uint8Array(32)", "new Uint8Array(4)"]),
        ("SubtleCrypto.prototype", "deriveBits") => return Some(vec!["{ name: \"HKDF\", hash: \"SHA-256\", salt: new Uint8Array(16), info: new Uint8Array(4) }", "await crypto.subtle.importKey(\"raw\", new Uint8Array(16), \"HKDF\", false, [\"deriveBits\"])", "256"]),
        ("SubtleCrypto.prototype", "deriveKey") => return Some(vec!["{ name: \"HKDF\", hash: \"SHA-256\", salt: new Uint8Array(16), info: new Uint8Array(4) }", "await crypto.subtle.importKey(\"raw\", new Uint8Array(16), \"HKDF\", false, [\"deriveKey\"])", "{ name: \"AES-GCM\", length: 256 }", "true", "[\"encrypt\"]"]),
        ("SubtleCrypto.prototype", "wrapKey") => return Some(vec!["\"raw\"", "await crypto.subtle.generateKey({ name: \"AES-GCM\", length: 256 }, true, [\"encrypt\"])", "await crypto.subtle.generateKey({ name: \"AES-KW\", length: 256 }, true, [\"wrapKey\"])", "\"AES-KW\""]),
        ("SubtleCrypto.prototype", "unwrapKey") => return Some(vec!["\"raw\"", "new Uint8Array(40)", "await crypto.subtle.generateKey({ name: \"AES-KW\", length: 256 }, true, [\"unwrapKey\"])", "\"AES-KW\"", "\"AES-GCM\"", "true", "[\"encrypt\"]"]),
        ("SubtleCrypto.prototype", "getPublicKey") => return Some(vec!["(await crypto.subtle.generateKey({ name: \"Ed25519\" }, true, [\"sign\", \"verify\"])).privateKey", "[\"verify\"]"]),
        ("SubtleCrypto.prototype", "encapsulateBits") => return Some(vec!["{ name: \"ML-KEM-768\" }", "(await crypto.subtle.generateKey({ name: \"ML-KEM-768\" }, true, [\"encapsulateBits\", \"decapsulateBits\"])).publicKey"]),
        ("SubtleCrypto.prototype", "encapsulateKey") => return Some(vec!["{ name: \"ML-KEM-768\" }", "(await crypto.subtle.generateKey({ name: \"ML-KEM-768\" }, true, [\"encapsulateKey\", \"decapsulateKey\"])).publicKey", "{ name: \"AES-GCM\", length: 256 }", "true", "[\"encrypt\"]"]),
        ("SubtleCrypto.prototype", "decapsulateBits") => return Some(vec!["{ name: \"ML-KEM-768\" }", "(await crypto.subtle.generateKey({ name: \"ML-KEM-768\" }, true, [\"encapsulateBits\", \"decapsulateBits\"])).privateKey", "new Uint8Array(1088)"]),
        ("SubtleCrypto.prototype", "decapsulateKey") => return Some(vec!["{ name: \"ML-KEM-768\" }", "(await crypto.subtle.generateKey({ name: \"ML-KEM-768\" }, true, [\"encapsulateKey\", \"decapsulateKey\"])).privateKey", "new Uint8Array(1088)", "{ name: \"AES-GCM\", length: 256 }", "true", "[\"decrypt\"]"]),
        ("ReadableStream", "from") => return Some(vec!["[1, 2, 3]"]),
        ("EventTarget.prototype", "dispatchEvent") => return Some(vec!["new Event(\"x\")"]),
        ("ReadableStream.prototype", "pipeThrough") => return Some(vec!["new TransformStream<Uint8Array, Uint8Array>({ transform(chunk, c) { c.enqueue(chunk); } })"]),
        ("ReadableStream.prototype", "pipeTo") => return Some(vec!["new WritableStream<Uint8Array>({ write() {} })"]),
        ("ReadableStreamDefaultController.prototype", "enqueue")
        | ("TransformStreamDefaultController.prototype", "enqueue") => return Some(vec!["new Uint8Array(1)"]),
        ("ReadableStreamDefaultController.prototype", "error")
        | ("WritableStreamDefaultController.prototype", "error")
        | ("TransformStreamDefaultController.prototype", "error") => return Some(vec!["new Error(\"e\")"]),
        ("TextEncoder.prototype", "encodeInto") => return Some(vec!["\"a\"", "new Uint8Array(4)"]),
        ("URL", "createObjectURL") => return Some(vec!["new Blob([\"a\"])"]),
        ("node:url", "URLPatternList") => return Some(vec!["[new URLPattern(\"/a/:b\")]"]),
        ("node:url.URLPatternList.prototype", "exec") | ("node:url.URLPatternList.prototype", "test") => return Some(vec!["\"http://example.com/a/1\""]),
        ("globals", "clearTimeout") => return Some(vec!["setTimeout(() => {}, 1)"]),
        ("globals", "clearInterval") => return Some(vec!["setInterval(() => {}, 1)"]),
        ("globals", "clearImmediate") => return Some(vec!["setImmediate(() => {})"]),
        ("globals", "fetch") => return Some(vec!["\"http://127.0.0.1:1/\""]),
        ("node:perf_hooks", "PerformanceEntry") => return Some(vec!["\"m\"", "\"mark\"", "0", "1"]),
        ("node:perf_hooks", "PerformanceMeasure") => return Some(vec!["\"m\"", "0", "1"]),
        ("node:perf_hooks", "PerformanceObserver") => return Some(vec!["() => {}"]),
        ("node:perf_hooks", "PerformanceObserverEntryList") => return Some(vec!["[]"]),
        ("node:perf_hooks", "createSlidingWindowHistogram") => return Some(vec!["({ chunks: 4, recordsPerChunk: 100 })"]),
        ("node:perf_hooks", "timerify") => return Some(vec!["() => 1"]),
        ("node:test", "before")
        | ("node:test", "after")
        | ("node:test", "beforeEach")
        | ("node:test", "afterEach") => return Some(vec!["() => {}"]),
        ("node:console", "createTask") => return Some(vec!["\"t\""]),
        ("node:module", "wrap") => return Some(vec!["\"return 1;\""]),
        ("node:module", "findPackageJSON") => return Some(vec!["\".\""]),
        ("node:module", "findSourceMap") => return Some(vec!["\"a.js\""]),
        ("node:test/reporters", "tap")
        | ("node:test/reporters", "spec")
        | ("node:test/reporters", "dot")
        | ("node:test/reporters", "junit")
        | ("node:test/reporters", "lcov")
        | ("node:test/reporters", "tree") => return Some(vec!["(async function* () { yield { type: \"test:pass\" }; })()"]),
        ("node:domain.Domain.prototype", "add") | ("node:domain.Domain.prototype", "remove") => return Some(vec!["domain.create()"]),
        ("node:trace_events", "createTracing") => return Some(vec!["({ categories: [\"node\"] })"]),
        ("node:zlib", "createZipArchive") | ("node:zlib", "createZipArchiveSync") => {
            return Some(vec!["(function* () { yield zlib.ZipEntry.createSync(\"a.txt\", \"hi\"); })()"]);
        }
        ("node:zlib.ZipEntry", "createStream") => {
            return Some(vec!["\"a.txt\"", "(async function* () { yield \"hi\"; })()"]);
        }
        ("node:zlib.ZipEntry", "read") => return Some(vec!["new Uint8Array(0)"]),
        ("node:vfs", "registerProvider") => {
            return Some(vec!["({ name: \"m\", canHandle: () => false, create: () => new vfs.MemoryProvider() })"]);
        }
        ("node:vfs.ComposableProvider.prototype", "lutimesSync")
        | ("node:vfs.ComposableProvider.prototype", "utimesSync")
        | ("node:vfs.MemoryProvider.prototype", "lutimesSync")
        | ("node:vfs.MemoryProvider.prototype", "utimesSync")
        | ("node:vfs.VirtualFileSystem.prototype", "lutimesSync")
        | ("node:vfs.VirtualFileSystem.prototype", "utimesSync") => return Some(vec!["\"/a\"", "0", "0"]),
        ("node:vfs.VirtualFileSystem.prototype", "access")
        | ("node:vfs.VirtualFileSystem.prototype", "lstat")
        | ("node:vfs.VirtualFileSystem.prototype", "opendir")
        | ("node:vfs.VirtualFileSystem.prototype", "rm")
        | ("node:vfs.VirtualFileSystem.prototype", "stat")
        | ("node:vfs.VirtualFileSystem.prototype", "watchFile") => return Some(vec!["\"/a\"", "() => {}"]),
        ("node:vfs.VirtualFileSystem.prototype", "fstat") => return Some(vec!["0", "() => {}"]),
        ("node:vfs.VirtualFileSystem.prototype", "read")
        | ("node:vfs.VirtualFileSystem.prototype", "write") => {
            return Some(vec!["0", "new Uint8Array(4)", "0", "4", "0", "() => {}"]);
        }
        ("node:vfs.VirtualFileSystem.prototype", "readSync") => {
            return Some(vec!["0", "new Uint8Array(4)", "0", "4", "0"]);
        }
        ("node:vfs.VirtualFileSystem.prototype", "truncate") => return Some(vec!["\"/a\"", "0", "() => {}"]),
        ("node:vfs.VirtualFileSystem.prototype", "writeFile") => return Some(vec!["\"/a\"", "\"hi\"", "() => {}"]),
        _ => {}
    }
    let base = surface.strip_suffix(".prototype")?;
    let f = fields(base)?;
    match name {
        "add" | "subtract" => Some(vec![duration]),
        "with" => Some(vec![f]),
        "round" => Some(vec![round]),
        "withCalendar" => Some(vec!["\"iso8601\""]),
        _ => None,
    }
}

/// An expression of each type the checker names in an `expected` message.
pub fn witness(ty: &str) -> Option<String> {
    let ty = ty.trim();
    let simple = match ty {
        "number" => Some("1"),
        "string" => Some("\"a\""),
        "boolean" => Some("true"),
        "bigint" => Some("1n"),
        "void" => Some("undefined"),
        "unknown" => Some("1"),
        "object" => Some("({ a: 1 })"),
        "number[]" => Some("[1, 2, 3]"),
        "string[]" => Some("[\"a\", \"b\"]"),
        "boolean[]" => Some("[true]"),
        "unknown[]" => Some("[1, 2]"),
        "Uint8Array" | "Buffer" => Some("new Uint8Array(4)"),
        "ArrayBuffer" => Some("new ArrayBuffer(8)"),
        "Date" => Some("new Date(0)"),
        "RegExp" => Some("/a/"),
        "URL" => Some("new URL(\"http://example.com/\")"),
        "Duration" => Some("Temporal.Duration.from({ hours: 1 })"),
        "Instant" => Some("Temporal.Instant.fromEpochMilliseconds(0)"),
        "PlainDate" => Some("new Temporal.PlainDate(2026, 1, 1)"),
        "PlainTime" => Some("new Temporal.PlainTime(1, 0, 0)"),
        "PlainDateTime" => Some("new Temporal.PlainDateTime(2026, 1, 1)"),
        "PlainYearMonth" => Some("new Temporal.PlainYearMonth(2026, 1)"),
        "PlainMonthDay" => Some("new Temporal.PlainMonthDay(1, 1)"),
        _ => None,
    };
    if let Some(s) = simple {
        return Some(s.to_string());
    }
    for (prefix, make) in [("Set<", "new {ty}()"), ("Map<", "new {ty}()"), ("Iterable<", "[]"), ("Record<", "({})")] {
        if ty.starts_with(prefix) && ty.ends_with('>') {
            return Some(make.replace("{ty}", ty));
        }
    }
    if let Some(inner) = ty.strip_suffix("[]") {
        return witness(inner).map(|w| format!("[{w}]"));
    }
    if let Some(inner) = ty.strip_prefix("Promise<").and_then(|s| s.strip_suffix('>')) {
        return witness(inner).map(|w| format!("Promise.resolve({w})"));
    }
    if let Some((params, ret)) = ty.split_once("=>")
        && params.trim().starts_with('(')
        && params.trim().ends_with(')')
    {
        // Named rather than spelled: the parameter list here is a list of
        // *types*, and writing it out as a lambda's parameters is a program
        // only as long as every one of them happens to be an identifier.
        // `(number, number, number[]) => boolean` is what an array callback
        // shows as once it takes the array, and `number[]` is not a name.
        let inner = params.trim();
        let inner = &inner[1..inner.len() - 1];
        let n = top_level_parts(inner);
        let names: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
        let head = format!("({})", names.join(", "));
        let ret = ret.trim();
        if ret == "void" {
            return Some(format!("{head} => {{}}"));
        }
        return witness(ret).map(|r| format!("{head} => {r}"));
    }
    None
}

/// How many types a rendered parameter list holds, counting only the commas
/// that are not inside a nested one.
fn top_level_parts(inner: &str) -> usize {
    if inner.trim().is_empty() {
        return 0;
    }
    let mut depth = 0i32;
    let mut parts = 1;
    for c in inner.chars() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => parts += 1,
            _ => {}
        }
    }
    parts
}

/// A receiver that is a namespace object rather than an expression that
/// builds a value: `performance`, `crypto.subtle`, `navigator`. Reading one
/// as a value is refused on purpose, so it is asked through a member call.
pub fn bare(recv: &str) -> bool {
    !recv.is_empty() && recv.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// A member name no surface will ever have, which is what asks a static
/// surface whether it exists without naming anything it might really hold.
pub const ABSENT_MEMBER: &str = "__ferrits_ledger_probe__";

/// The module a surface belongs to, for a `node:` surface, or `None`.
pub fn module_of(surface: &str) -> Option<&str> {
    if surface.starts_with("node:") {
        // `node:fs.Stats.prototype` is `node:fs`'s; `node:fs/promises` keeps
        // its slash and `node:test/reporters` its own name.
        Some(surface.split('.').next().unwrap_or(surface))
    } else {
        None
    }
}

/// `node:fs.Stats.prototype` and `node:fs.Stats` both name the class `Stats`.
pub fn class_of(surface: &str) -> Option<&str> {
    let mut parts = surface.split('.');
    let _module = parts.next()?;
    let second = parts.next()?;
    if second.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        Some(second)
    } else {
        None
    }
}

/// The identifier a probe binds a module's namespace to.
pub fn binding_of(module: &str) -> String {
    let bare = module.strip_prefix("node:").unwrap_or(module);
    let mut s: String = bare.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    // A few would shadow a global the probe also wants.
    if matches!(s.as_str(), "process" | "console" | "test" | "module" | "crypto" | "performance") {
        s.push('_');
    }
    s
}

/// The import lines a probe of this surface needs.
pub fn imports_for(surface: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(module) = module_of(surface) {
        lines.push(format!("import * as {} from \"{module}\";", binding_of(module)));
        if let Some(class) = class_of(surface)
            && !matches!(
                class,
                "Cipheriv" | "Decipheriv" | "Hash" | "Hmac" | "ReadStream" | "WriteStream" | "DynamicLibrary"
            )
        {
            lines.push(format!("import {{ {class} }} from \"{module}\";"));
        }
    }
    if surface == "node:stream/promises" || surface == "node:http.OutgoingMessage.prototype" {
        lines.push("import * as stream from \"node:stream\";".to_string());
    }
    if surface == "node:http.Agent.prototype"
        || surface == "node:https.Agent.prototype"
        || surface == "node:http.ServerResponse.prototype"
        || surface == "node:http.ClientRequest.prototype"
        || surface == "node:http2"
    {
        lines.push("import * as net from \"node:net\";".to_string());
    }
    if surface == "node:https.Agent.prototype" {
        lines.push("import * as http from \"node:http\";".to_string());
    }
    if surface.starts_with("node:readline.promises") {
        lines.push("import * as readline_promises from \"node:readline/promises\";".to_string());
    }
    // The two surfaces whose receiver or argument is a `.wasm` module, which
    // `files` writes beside the probe.
    if surface == "WebAssembly.Memory.prototype" {
        lines.push("import * as m from \"./memory.wasm\";".to_string());
    } else if surface == "node:diagnostics_channel.Channel.prototype" {
        lines.push("import { AsyncLocalStorage } from \"node:async_hooks\";".to_string());
    } else if surface.starts_with("node:wasi") {
        lines.push("import * as prog from \"./wasi.wasm\";".to_string());
        lines.push("import * as reactor from \"./reactor.wasm\";".to_string());
    }
    lines
}

/// A complete probe program for a member whose usage needs a syntactic context
/// (an `async` function, a named import, or a test callback) that a single
/// argument list cannot express.
pub fn custom_probe(surface: &str, name: &str) -> Option<String> {
    let s = match (surface, name) {
        ("node:assert", "rejects") => {
            "import * as assert from \"node:assert\";\nasync function _p() { await assert.rejects(async () => {}); }\nconsole.log(\"probed\");\n"
        }
        ("node:stream/web", "ReadableStreamTee") => {
            "import * as stream_web from \"node:stream/web\";\nconst rs = new stream_web.ReadableStream<Uint8Array>({ pull(c) { c.close(); } });\nconst _p = stream_web.ReadableStreamTee(rs);\nconsole.log(\"probed\");\n"
        }
        ("node:assert", "doesNotReject") => {
            "import * as assert from \"node:assert\";\nasync function _p() { await assert.doesNotReject(async () => {}); }\nconsole.log(\"probed\");\n"
        }
        ("node:assert/strict", "rejects") => {
            "import * as assert_strict from \"node:assert/strict\";\nasync function _p() { await assert_strict.rejects(async () => {}); }\nconsole.log(\"probed\");\n"
        }
        ("node:assert/strict", "doesNotReject") => {
            "import * as assert_strict from \"node:assert/strict\";\nasync function _p() { await assert_strict.doesNotReject(async () => {}); }\nconsole.log(\"probed\");\n"
        }
        ("node:assert/strict", "strict") => {
            "import * as assert_strict from \"node:assert/strict\";\nconst v = assert_strict.strict;\nv.equal(1, 1);\nconsole.log(\"probed\");\n"
        }
        ("node:net/promises", "isIP") => {
            "import { isIP } from \"node:net/promises\";\nisIP(\"127.0.0.1\");\nconsole.log(\"probed\");\n"
        }
        ("node:net/promises", "isIPv4") => {
            "import { isIPv4 } from \"node:net/promises\";\nisIPv4(\"127.0.0.1\");\nconsole.log(\"probed\");\n"
        }
        ("node:net/promises", "isIPv6") => {
            "import { isIPv6 } from \"node:net/promises\";\nisIPv6(\"::1\");\nconsole.log(\"probed\");\n"
        }
        ("node:tty", "ReadStream") => {
            "import { ReadStream } from \"node:tty\";\nconst v = new ReadStream(0);\nconsole.log(\"probed\");\n"
        }
        ("node:tty", "WriteStream") => {
            "import { WriteStream } from \"node:tty\";\nconst v = new WriteStream(1);\nconsole.log(\"probed\");\n"
        }
        ("node:fs", "ReadStream") => {
            "import { ReadStream } from \"node:fs\";\nconst v = new ReadStream(\"a.txt\");\nconsole.log(\"probed\");\n"
        }
        ("node:fs", "FileReadStream") => {
            "import { FileReadStream } from \"node:fs\";\nconst v = new FileReadStream(\"a.txt\");\nconsole.log(\"probed\");\n"
        }
        ("node:ffi", "dlopen") => {
            "import { dlopen } from \"node:ffi\";\nconst { lib } = dlopen(null, { abs: { arguments: [\"int32\"], return: \"int32\" } });\nconsole.log(\"probed\");\n"
        }
        ("node:test", "expectFailure") => {
            "import * as test_ from \"node:test\";\ntest_.test(\"t\", async (ctx) => { await test_.expectFailure(ctx, () => { throw new Error(\"e\"); }); });\nconsole.log(\"probed\");\n"
        }
        _ => return None,
    };
    Some(s.to_string())
}

fn prop_access(base: &str, name: &str) -> String {
    if is_ident(name) {
        format!("{base}.{name}")
    } else {
        let key = serde_json::to_string(name).unwrap_or_else(|_| format!("\"{name}\""));
        format!("{base}[{key}]")
    }
}

/// The holder expression a symbol probe indexes into, for both prototype
/// surfaces (via `wrapper` or `receivers`) and static/module surfaces.
pub fn symbol_holder(surface: &str, receivers: &BTreeMap<&str, &str>) -> Option<String> {
    if let Some((_, recv)) = wrapper(surface) {
        return Some(recv.to_string());
    }
    if surface.ends_with(".prototype") {
        return receivers.get(surface).map(|r| {
            if bare(r) || r.starts_with("new ") { (*r).to_string() } else { format!("({r})") }
        });
    }
    if surface.is_empty() || surface == "globals" {
        return None;
    }
    if let Some(module) = module_of(surface) {
        let rest: Vec<&str> = surface.split('.').skip(1).collect();
        if let Some(class) = class_of(surface) {
            let mut path = vec![class];
            path.extend(rest.iter().skip(1).copied());
            return Some(path.join("."));
        }
        let mut path = vec![binding_of(module)];
        path.extend(rest.iter().map(|s| (*s).to_string()));
        return Some(path.join("."));
    }
    Some(surface.to_string())
}

/// How a program spells a member, or `None` where no probe can.
pub fn target_of(surface: &str, name: &str, receivers: &BTreeMap<&str, &str>) -> Option<String> {
    if surface.is_empty() || surface == "globals" {
        if !name.is_empty() && !is_ident(name) {
            return None;
        }
        return Some(name.to_string());
    }
    if let Some((_, recv)) = wrapper(surface) {
        return Some(prop_access(recv, name));
    }
    if surface.ends_with(".prototype") {
        return receivers.get(surface).map(|r| {
            let base = if bare(r) || r.starts_with("new ") { (*r).to_string() } else { format!("({r})") };
            prop_access(&base, name)
        });
    }
    if let Some(module) = module_of(surface) {
        let rest: Vec<&str> = surface.split('.').skip(1).collect();
        if name.is_empty() {
            return None;
        }
        if let Some(class) = class_of(surface) {
            let mut path = vec![class];
            path.extend(rest.iter().skip(1).copied());
            return Some(prop_access(&path.join("."), name));
        }
        let mut path = vec![binding_of(module)];
        path.extend(rest.iter().map(|s| (*s).to_string()));
        return Some(prop_access(&path.join("."), name));
    }
    if surface == "Promise" && name == "withResolvers" {
        return Some("Promise.withResolvers<number>".to_string());
    }
    // A language static, a namespace or a global object: `Math.max`,
    // `Temporal.Now.instant`, `process.argv`, `URL.canParse`.
    Some(prop_access(surface, name))
}

/// A whole probe: the imports, the receiver's wrapper if any, the statement
/// and a line of output so an empty program is never mistaken for a probe.
pub fn program(surface: &str, stmt: &str) -> String {
    let mut lines = imports_for(surface);
    match wrapper(surface) {
        Some((template, _)) => lines.push(template.replace("{stmt}", stmt)),
        None => lines.push(stmt.to_string()),
    }
    lines.push("console.log(\"probed\");".to_string());
    lines.join("\n") + "\n"
}

/// A program that asks whether a surface's type exists here at all.
///
/// A prototype surface is asked by building its receiver: if the receiver
/// does not compile, none of that prototype's members can be reached to ask
/// about, and they share one reason. A static surface cannot be asked by
/// naming it, reading `Math` alone being a first-class builtin this compiler
/// refuses on purpose, so it is asked by calling a member it certainly does
/// not have: one that exists answers about the member and one that does not
/// answers about itself. A node module is asked the same way through its
/// namespace import.
pub fn surface_probe(surface: &str, receivers: &BTreeMap<&str, &str>) -> Option<String> {
    if let Some(recv) = receivers.get(surface) {
        if bare(recv) {
            // A bare namespace receiver (`performance`, `crypto`,
            // `crypto.subtle`, `navigator`) cannot be evaluated as
            // `const v = {recv}`, and probing `{recv}.{ABSENT_MEMBER}()`
            // fails with `Undeclared`, which `check_surfaces` marks as
            // `Absent::Type` for any surface in `receivers`. Skip the
            // surface pre-check so each member is probed directly.
            return None;
        }
        return Some(program(surface, &format!("const v = {recv};\nconsole.log(typeof v);")));
    }
    if surface.is_empty() || surface == "globals" || surface.ends_with(".prototype") {
        return None;
    }
    if let Some(module) = module_of(surface) {
        if surface != module {
            return None;
        }
        return Some(program(surface, &format!("{}.{ABSENT_MEMBER}();", binding_of(module))));
    }
    Some(program(surface, &format!("const v = {surface}.{ABSENT_MEMBER}();\nconsole.log(typeof v);")))
}

/// The argument lists to try before reading any error: prefixes of the
/// palette, or the exact list where one is written down.
pub fn first_round(surface: &str, name: &str) -> Vec<Vec<String>> {
    if let Some(e) = exact(surface, name) {
        return vec![e.into_iter().map(String::from).collect()];
    }
    let p = palette(surface);
    (0..=p.len().min(3)).map(|n| p[..n].iter().map(|s| (*s).to_string()).collect()).collect()
}

/// Argument lists worth trying, given what the compiler said about the last.
///
/// Three things it says are worth acting on: how many arguments it wanted,
/// what type it wanted for one of them, and that it wanted a callback. Each
/// turns into a small number of further candidates rather than a search.
pub fn next_round(surface: &str, error: &str, tried: &[Vec<String>]) -> Vec<Vec<String>> {
    let palette: Vec<String> = palette(surface).into_iter().map(String::from).collect();
    let mut out: Vec<Vec<String>> = Vec::new();

    if let Some(want) = arity_wanted(error) {
        if palette.is_empty() {
            out.push(vec!["1".to_string(); want]);
        } else {
            // The palette's prefix of that length, its suffix, every window,
            // and for one argument every item on its own: a callback is
            // usually the last item and a path the first.
            let n = palette.len();
            if want <= n {
                for start in 0..=(n - want) {
                    out.push(palette[start..start + want].to_vec());
                }
            } else {
                out.push(palette.iter().cycle().take(want).cloned().collect());
            }
            if want == 1 {
                for item in &palette {
                    out.push(vec![item.clone()]);
                }
            }
            for cb in ["() => {}", "(e: Error | null) => {}", "(x: number) => x"] {
                if want >= 1 {
                    let mut cand: Vec<String> = palette.iter().take(want - 1).cloned().collect();
                    cand.push(cb.to_string());
                    out.push(cand);
                }
            }
        }
    }

    if let Some(ty) = expected_type(error)
        && let Some(w) = witness(&ty)
    {
        for base in tried {
            for i in 0..base.len() {
                let mut cand = base.clone();
                cand[i] = w.clone();
                out.push(cand);
            }
            let mut cand = base.clone();
            cand.push(w.clone());
            out.push(cand);
        }
        if tried.is_empty() {
            out.push(vec![w]);
        }
    }

    // "takes an array, got ..." and "needs a `Readable`, got ..." name the
    // type in words rather than between backticks.
    let mut named: Vec<String> = Vec::new();
    if error.contains("takes an array") || error.contains("needs an array") || error.contains("wants an array") {
        named.push("[1, 2]".to_string());
    }
    if error.contains("takes a string") || error.contains("needs a string") {
        named.push("\"a\"".to_string());
    }
    for lead in ["needs a `", "takes a `", "wants a `"] {
        if let Some(i) = error.find(lead) {
            let rest = &error[i + lead.len()..];
            if let Some(end) = rest.find('`')
                && let Some(w) = witness(&rest[..end])
            {
                named.push(w);
            }
        }
    }
    for w in named {
        for base in tried {
            for i in 0..base.len() {
                let mut cand = base.clone();
                cand[i] = w.clone();
                out.push(cand);
            }
        }
        out.push(vec![w]);
    }

    if ["needs a callback", "takes a callback", "takes a function", "needs a function"].iter().any(|s| error.contains(s)) {
        // A nullary callback as well as a unary one: `Promise.try(f)` calls
        // `f` with nothing, and a callback declared to take an argument it is
        // never given is a different error from the one being answered here.
        for cb in ["() => {}", "() => 1", "(x: number) => x"] {
            for base in tried {
                let mut cand = base.clone();
                cand.push(cb.to_string());
                out.push(cand);
            }
            out.push(vec![cb.to_string()]);
        }
    }

    let mut uniq: Vec<Vec<String>> = Vec::new();
    for c in out {
        if !uniq.contains(&c) && !tried.contains(&c) {
            uniq.push(c);
        }
    }
    uniq.truncate(8);
    uniq
}

/// `takes 1..2 argument(s)` or `expects at least 1 argument(s)`: how many.
///
/// Two spellings, because a member of a `lib/` class is checked as a program
/// function rather than as a table row.
fn arity_wanted(error: &str) -> Option<usize> {
    if let Some(i) = error.find("takes ") {
        let rest = &error[i + 6..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let mut want: usize = digits.parse().ok()?;
        let after = &rest[digits.len()..];
        if let Some(r) = after.strip_prefix("..") {
            let hi: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            want = hi.parse().ok()?;
        }
        if after.contains("argument") || after.trim_start().starts_with("argument") || after.starts_with("..") {
            return Some(want);
        }
    }
    for (word, n) in [("takes one argument", 1), ("takes two arguments", 2), ("takes three arguments", 3)] {
        if error.contains(word) {
            return Some(n);
        }
    }
    if let Some(i) = error.find("expects at least ") {
        let rest = &error[i + 17..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        return digits.parse().ok();
    }
    None
}

/// The type between the backticks of `expected \`T\`, found`.
fn expected_type(error: &str) -> Option<String> {
    let i = error.find("expected `")?;
    let rest = &error[i + 10..];
    let end = rest.find("`, found")?;
    Some(rest[..end].to_string())
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
