//! The record shapes the runtime lays out, and the one condition that makes
//! that sound.
//!
//! A shape is not a type the runtime has ever been able to build, and the
//! reason given for that was too broad. What the runtime cannot lay out is a
//! shape that is generic: `Promise.allSettled` answers `{ status, value: T }`
//! where `T` is whatever was passed at the call, and its representation is a
//! decision the compiler makes per call site, so C has nothing to write into
//! the second slot. That is why its objects are built by an emitted loop.
//!
//! A record here is the opposite case. Its fields are fixed, they are the same
//! for every program, and the layout is therefore known before any program is
//! read. `{ address: string, family: number }` is sixteen bytes holding a
//! pointer and a double, always, and `ts_alloc` plus two stores is the whole of
//! building one. What the runtime never has to know is the shape's identity:
//! the id is interning order and varies per program, so the counting
//! operations travel as an argument, emitted by the compiler at the call
//! through `Arg::Ops`. The runtime is handed a table and a size and writes
//! fields; it never names a shape.
//!
//! Each record is written in **node's enumeration order**, which is not a
//! matter of taste: `intern_shape` takes the key order from the order the
//! fields arrive in, and that is what `JSON.stringify` and `console.log` print.
//! `{ address, family }` in the other order would be a divergence in both.
//!
//! Two conditions make the layout sound, and `abi-check` holds both.
//!
//! **The order in memory is alphabetical and is not the order written here.**
//! Two object literals with their keys in different orders have to share one
//! set of offsets, so the fields are sorted by name for layout and kept as
//! written for enumeration. Writing the C struct in declaration order is the
//! mistake this sentence exists to stop, and it is silent memory corruption
//! rather than a build failure, which is why the check compares the two rather
//! than trusting either.
//!
//! **Every field is `Repr::F64`.** Representation selection may hold a
//! `number` as an integer, and a field it decided that way would be eight
//! bytes of `i64` where C wrote a `double`. Pinning it here is what keeps the
//! layout a function of the field list alone.

use std::sync::Arc;
use super::*;
use crate::infer::Field;
use crate::ty::Repr;

pub struct Record {
    /// The C struct is this name with `TsRec` in front of it, which is what
    /// `abi-check` looks for.
    pub name: &'static str,
    /// In node's enumeration order, which is what `JSON.stringify` and
    /// `console.log` print. The layout is alphabetical whatever this says.
    pub fields: fn() -> Vec<Field>,
    /// What node's object holds that this record leaves out, for a record
    /// that is a part of node's rather than the whole of it.
    ///
    /// A member no record has reads `undefined` through a type that calls it
    /// optional, which is node's answer for a name node has not got either.
    /// For one of these it would be `undefined` where node has a value, so
    /// the relation refuses the read and `left_out` names it.
    pub omits: &'static [&'static str],
}

macro_rules! records {
    ($($(#[omits($($o:ident),* $(,)?)])? $name:ident { $($f:ident : $t:tt),* $(,)? })*) => {
        pub static RECORDS: &[Record] = &[
            $(
                Record {
                    name: stringify!($name),
                    omits: &[$($(stringify!($o)),*)?],
                    fields: || vec![$(Field {
                        optional: false,
                        name: stringify!($f).trim_start_matches("r#").into(),
                        ty: t!(&Ty::Void, $t),
                        // Every field but a boolean is a pointer or a double,
                        // and a boolean is neither: read back at `Repr::F64` a
                        // `1.0` is the bits `3ff0000000000000`, whose low bit
                        // is clear, so `isWordLike` answered false for every
                        // word until this said which representation it is.
                        repr: if matches!(t!(&Ty::Void, $t), Ty::Bool) {
                            Repr::Int
                        } else {
                            Repr::F64
                        },
                    }),*],
                },
            )*
        ];
    };
}

records! {
    GPUTextureDescriptorRaw {
        depthOrArrayLayers: Num, dimension: Str, format: Str, height: Num, label: Str,
        mipLevelCount: Num, sampleCount: Num, textureBindingViewDimension: Str,
        usage: Num, viewFormats: [Str], width: Num
    }
    GPUTextureViewDescriptorRaw {
        arrayLayerCount: Num, aspect: Str, baseArrayLayer: Num, baseMipLevel: Num,
        dimension: Str, format: Str, hasArrayLayerCount: Bool, hasMipLevelCount: Bool,
        label: Str, mipLevelCount: Num, swizzle: Str, usage: Num
    }
    GPUSamplerDescriptorRaw {
        addressModeU: Str, addressModeV: Str, addressModeW: Str, compare: Str,
        label: Str, lodMaxClamp: Num, lodMinClamp: Num, magFilter: Str,
        maxAnisotropy: Num, minFilter: Str, mipmapFilter: Str
    }
    GPUTextureCopyRaw {
        aspect: Str, mipLevel: Num, originX: Num, originY: Num, originZ: Num, texture: GPUValue
    }
    GPUBufferCopyRaw {
        buffer: (Opt<GPUValue>), bytesPerRow: Num, hasBytesPerRow: Bool,
        hasRowsPerImage: Bool, offset: Num, rowsPerImage: Num
    }
    GPUExtentRaw { depthOrArrayLayers: Num, height: Num, width: Num }
    GPUVertexAttributeRaw { format: Str, offset: Num, shaderLocation: Num }
    GPUVertexBufferLayoutRaw { arrayStride: Num, attributes: [(Rec<GPUVertexAttributeRaw>)], stepMode: Str }
    GPUVertexStateRaw { buffers: [(Null<(Rec<GPUVertexBufferLayoutRaw>)>)], constantNames: [Str], constantValues: (Prim<F64>), entryPoint: Str, hasEntryPoint: Bool, module: GPUValue }
    GPUBlendComponentRaw { dstFactor: Str, operation: Str, srcFactor: Str }
    GPUBlendStateRaw { alpha: (Rec<GPUBlendComponentRaw>), color: (Rec<GPUBlendComponentRaw>) }
    GPUColorTargetStateRaw { blend: (Opt<(Rec<GPUBlendStateRaw>)>), format: Str, writeMask: Num }
    // `Buffer.prototype.toJSON()`: `{ type: "Buffer", data: number[] }`.
    BufferJson { r#type: Str, data: [Num] }
    GPUFragmentStateRaw { constantNames: [Str], constantValues: (Prim<F64>), entryPoint: Str, hasEntryPoint: Bool, module: GPUValue, targets: [(Null<(Rec<GPUColorTargetStateRaw>)>)] }
    GPUPrimitiveStateRaw { cullMode: Str, frontFace: Str, stripIndexFormat: Str, topology: Str, unclippedDepth: Bool }
    GPUMultisampleStateRaw { alphaToCoverageEnabled: Bool, count: Num, mask: Num }
    GPUStencilFaceStateRaw { compare: Str, depthFailOp: Str, failOp: Str, passOp: Str }
    GPUDepthStencilStateRaw { depthBias: Num, depthBiasClamp: Num, depthBiasSlopeScale: Num, depthCompare: Str, depthWriteEnabled: Bool, format: Str, hasDepthWriteEnabled: Bool, stencilBack: (Rec<GPUStencilFaceStateRaw>), stencilFront: (Rec<GPUStencilFaceStateRaw>), stencilReadMask: Num, stencilWriteMask: Num }
    GPURenderPipelineDescriptorRaw { depthStencil: (Opt<(Rec<GPUDepthStencilStateRaw>)>), fragment: (Opt<(Rec<GPUFragmentStateRaw>)>), label: Str, layout: (Opt<GPUValue>), multisample: (Rec<GPUMultisampleStateRaw>), primitive: (Rec<GPUPrimitiveStateRaw>), vertex: (Rec<GPUVertexStateRaw>) }
    GPUTimestampWritesRaw { beginningOfPassWriteIndex: Num, endOfPassWriteIndex: Num, hasBeginning: Bool, hasEnd: Bool, querySet: GPUValue }
    GPUColorRaw { a: Num, b: Num, g: Num, r: Num }
    GPURenderPassColorRaw { clearValue: (Rec<GPUColorRaw>), depthSlice: Num, hasDepthSlice: Bool, loadOp: Str, resolveTarget: (Opt<GPUValue>), storeOp: Str, view: GPUValue }
    GPURenderPassDepthStencilRaw { depthClearValue: Num, depthLoadOp: Str, depthReadOnly: Bool, depthStoreOp: Str, hasDepthClearValue: Bool, stencilClearValue: Num, stencilLoadOp: Str, stencilReadOnly: Bool, stencilStoreOp: Str, view: GPUValue }
    GPURenderPassDescriptorRaw { colorAttachments: [(Null<(Rec<GPURenderPassColorRaw>)>)], depthStencilAttachment: (Opt<(Rec<GPURenderPassDepthStencilRaw>)>), label: Str, maxDrawCount: Num, occlusionQuerySet: (Opt<GPUValue>), timestampWrites: (Opt<(Rec<GPUTimestampWritesRaw>)>) }
    GPURenderBundleEncoderDescriptorRaw { colorFormats: [(Null<Str>)], depthReadOnly: Bool, depthStencilFormat: Str, label: Str, sampleCount: Num, stencilReadOnly: Bool }
    // One `GPUBindGroupLayoutEntry`, whose four resource dictionaries are
    // flattened: a record has one shape, so `kind` says which of them the
    // rest of the fields belong to rather than four optional records.
    // What `copyExternalImageToTexture` says about the image beside the
    // texture it copies into: where in the source to start, whether to flip
    // it, and what the destination expects of its alpha.
    GPUExternalCopyRaw {
        originX: Num, originY: Num, flipY: Bool, colorSpace: Str, premultipliedAlpha: Bool
    }
    GPUDeviceLostRaw { reason: Str, message: Str }
    GPUBindGroupLayoutEntryRaw {
        binding: Num, visibility: Num, kind: Num,
        bufferType: Str, hasDynamicOffset: Bool, minBindingSize: Num,
        samplerType: Str, sampleType: Str, viewDimension: Str, multisampled: Bool,
        access: Str, format: Str
    }
    GPUComputePipelineDescriptorRaw { label: Str, layout: (Opt<GPUValue>), module: GPUValue, entryPoint: Str, hasEntryPoint: Bool, constantNames: [Str], constantValues: (Prim<F64>) }
    GPUCanvasConfigurationRaw { device: GPUValue, format: Str, usage: Num, viewFormats: [Str], colorSpace: Str, toneMappingMode: Str, alphaMode: Str, presentMode: Str }
    // The two the runtime answers with rather than reads, in the order the
    // specification's interfaces enumerate them.
    GPUCompilationMessageRaw { message: Str, type: Str, lineNum: Num, linePos: Num, offset: Num, length: Num }
    GPUPipelineResultRaw { pipeline: (Opt<GPUValue>), errorReason: Str, errorMessage: Str }
    // One segment of `Intl.Segmenter`, whose two shapes are node's two:
    // `isWordLike` is a property of a word segment and is absent under the
    // other granularities rather than false, so a record carrying it always
    // would print a key node does not have. The granularity is written at the
    // call, so which of the two a `segment` answers is settled while compiling.
    Segment { segment: Str, index: Num, input: Str }
    WordSegment { segment: Str, index: Num, input: Str, isWordLike: Bool }

    // One piece of what an `Intl` surface formatted, which is node's own
    // `{ type, value }` and is one record for three of them: a number's
    // `integer` and `group`, a list's `element`, and a date's `month` and the
    // literals between them are the same pair of strings under different
    // names. `Intl.RelativeTimeFormat` is the surface it cannot serve, node
    // giving a numeric part a third key naming the unit and a literal part
    // none. The two orders agree, node enumerating it as written and the
    // layout sorting to the same.
    IntlPart { type: Str, value: Str }

    // The same with the third key a range carries, which says which half of it
    // a piece came from. Its own record because the two orders differ here:
    // node enumerates `type, value, source` and the layout sorts `source`
    // first, which is the mistake `abi-check` exists to catch.
    IntlRangePart { type: Str, value: Str, source: Str }

    // The same with a third key that is on some pieces and not on others.
    // `Intl.RelativeTimeFormat.formatToParts` names the unit on the number and
    // leaves the key off the text around it, which `Object.keys` shows and a
    // null could not: an optional field is what gives a layout its presence
    // word, and the runtime clears that bit rather than storing a null. The
    // `unit` is the singular name the call passed, not the plural the text
    // may carry.
    IntlRelativePart { type: Str, value: Str, unit: (Opt<Str>) }

    // What `Intl.Locale.prototype.getTextInfo()` and `getWeekInfo()` answer.
    LocaleTextInfo { direction: Str }
    LocaleWeekInfo { firstDay: Num, weekend: [Num] }

    // What `setFromBase64` and `setFromHex` answer: how much of the input was
    // consumed and how many bytes reached the receiver. The two orders agree
    // here, node enumerating it as `read, written` and the layout sorting to
    // the same, which is not something to rely on and is why `abi-check`
    // compares them anyway.
    Transcoded { read: Num, written: Num }

    // What `dns.lookup` answers: one address and which family it is in. Node's
    // `family` is 4 or 6 rather than the platform's `AF_INET`, and 0 where the
    // request did not constrain it.
    LookupAddress { address: Str, family: Num }

    // What `lookupService` answers, which is `getnameinfo` rather than
    // anything the resolver does: an address and a port back to a name and a
    // service. The service is a string even where it is a number, because
    // that is what the platform's tables answer for a port with no name.
    ServiceName { hostname: Str, service: Str }

    // What `server.address()` and `socket.address()` answer. `family` is
    // `"IPv4"` or `"IPv6"` here and a number in `LookupAddress`, which is
    // node's inconsistency rather than this one's and is why they are two
    // records rather than one.
    AddressInfo { address: Str, family: Str, port: Num }

    // The second argument a `dgram` `message` listener is handed. Node calls
    // it `rinfo`, and `size` is the datagram's length, which is also
    // `msg.length`: node reports both and so does this.
    RemoteInfo { address: Str, family: Str, port: Num, size: Num }

    // `resolveMx`. Node's own documentation says this is `{ priority,
    // exchange }` and node 26 answers a `type` as well, in all three of its
    // APIs. What it answers is the contract, so the field is here; reading the
    // documentation rather than the answer would have produced a record that
    // stringifies differently from node's.
    Mx { exchange: Str, priority: Num, type: Str }

    // `resolveSrv`, and the one whose two orders differ: enumeration is
    // `name, port, priority, weight, type` and the layout is alphabetical, so
    // `type` sits between `priority` and `weight` in memory and last in every
    // printing. Writing the C struct in the order below is the mistake
    // `abi-check` exists to catch.
    Srv { name: Str, port: Num, priority: Num, weight: Num, type: Str }
    Naptr {
        flags: Str, service: Str, regexp: Str, replacement: Str,
        order: Num, preference: Num, type: (Opt<Str>),
    }
    CaaRaw { critical: Num, tag: Str, value: Str }

    // What `statfsSync` answers about the filesystem a path is on. Eight
    // numbers, in node's order, which is `statvfs`'s own except that `type` is
    // first: node reports the filesystem's magic number under a name POSIX
    // does not have, and it is the field a program actually looks at.
    //
    // `bigint: true` answers the same eight as `BigInt`, which is a second
    // record rather than a flag on this one and is refused by name.
    StatFs {
        type: Num,
        bsize: Num,
        frsize: Num,
        blocks: Num,
        bfree: Num,
        bavail: Num,
        files: Num,
        ffree: Num,
    }

    // What `performance.eventLoopUtilization` answers: how long the loop has
    // been busy, how long it has been waiting, and the first over their sum.
    // `utilization` is NaN over a span of nothing, which is node's answer for
    // a reading taken against itself.
    Elu { idle: Num, active: Num, utilization: Num }
    NodeTiming {
        name: Str,
        entryType: Str,
        startTime: Num,
        duration: Num,
        nodeStart: Num,
        v8Start: Num,
        bootstrapComplete: Num,
        environment: Num,
        loopStart: Num,
        loopExit: Num,
        idleTime: Num,
    }
    PerfJson {
        nodeTiming: (Rec<NodeTiming>),
        timeOrigin: Num,
        eventLoopUtilization: (Rec<Elu>),
    }
    HistogramJson {
        count: Num,
        min: Num,
        max: Num,
        mean: Num,
        exceeds: Num,
        stddev: Num,
        percentiles: (Record<Num>),
    }

    // What `path.parse` answers. Every member is a string and an absent one
    // is empty rather than missing, which is node's own shape: `parse("x")`
    // answers `{ root: '', dir: '', base: 'x', ext: '', name: 'x' }` and
    // `console.log` prints all five.
    ParsedPath { root: Str, dir: Str, base: Str, ext: Str, name: Str }

    // What `os.cpus()` answers one of per core, and the times it holds. Two
    // records rather than one because node's shape is nested, and the printing
    // is what settles that: `console.log` writes `times: { user: ... }` and a
    // flattened version would write five more fields at the top level.
    CpuTimes { user: Num, nice: Num, sys: Num, idle: Num, irq: Num }
    CpuInfo { model: Str, speed: Num, times: (Rec<CpuTimes>) }
    NetIfaceRaw {
        address: Str,
        cidr: (Null<Str>),
        family: Str,
        internal: Bool,
        mac: Str,
        name: Str,
        netmask: Str,
        scopeid: Num,
    }

    // What `subtle.generateKey` answers for the algorithms that have two
    // halves. Node enumerates `publicKey` first and bun the other way round,
    // which is a divergence between the engines rather than one here; node's
    // is the order kept.
    CryptoKeyPair { publicKey: CryptoKey, privateKey: CryptoKey }

    // The same two pointers as `CryptoKeyPair` and a different pair of types:
    // `crypto.generateKeyPairSync` hands out node's `KeyObject` where
    // `subtle.generateKey` hands out a `CryptoKey`. One layout each, because a
    // record is found by its name and the surface over the two differs.
    KeyObjectPair { publicKey: KeyObject, privateKey: KeyObject }

    // `process.memoryUsage()`. `heapTotal` and `heapUsed` are the allocator's
    // rather than an engine's, and `external` and `arrayBuffers` are zero
    // because there is nothing outside that heap to count: node reports what
    // V8 holds beside its own, and every byte here is in the one number.
    MemoryUsage { rss: Num, heapTotal: Num, heapUsed: Num, external: Num, arrayBuffers: Num }

    // What `ferrits:pty`'s `open` answers: the descriptor to read and write,
    // and the child to watch. Two numbers rather than a type of its own, which
    // would be a row in `ty::BUILTINS` and five exhaustive matches to carry a
    // pair a record already holds.
    PtySession { fd: Num, pid: Num }
    WindowFrame { timeStamp: Num, source: Str }
    GPUErrorResult { kind: Num, message: Str }
    WindowMonitor {
        id: Num, name: Str, current: Bool, x: Num, y: Num, width: Num, height: Num,
        positionKnown: Bool, workX: Num, workY: Num, workWidth: Num, workHeight: Num,
        workAreaKnown: Bool, scale: Num, refreshRate: Num
    }
    WindowEvent {
        type: Str, timeStamp: Num, windowId: Num,
        x: Num, y: Num, deltaX: Num, deltaY: Num, deltaUnit: Str, width: Num, height: Num,
        code: Str, key: Str, text: Str, button: Num, buttons: Num, modifiers: Num,
        repeat: Bool, start: Num, length: Num, candidates: ([Str]), candidateIndex: Num, candidateHorizontal: Bool,
        pointerId: BigInt, deviceId: BigInt, pressure: Num
    }

    // `process.cpuUsage()`, in microseconds, which is node's unit and not the
    // seconds `getrusage` reports.
    CpuUsage { user: Num, system: Num }

    // `process.resourceUsage()`, which is `getrusage` under node's names.
    ResourceUsage {
        userCPUTime: Num, systemCPUTime: Num, maxRSS: Num, sharedMemorySize: Num,
        unsharedDataSize: Num, unsharedStackSize: Num, minorPageFault: Num,
        majorPageFault: Num, swappedOut: Num, fsRead: Num, fsWrite: Num,
        ipcSent: Num, ipcReceived: Num, signalsCount: Num,
        voluntaryContextSwitches: Num, involuntaryContextSwitches: Num,
    }

    // `process.report.getReport()`, as far as a compiled program can answer
    // it. Node's report is eleven sections and its header twenty-five keys;
    // what is here is the part of the header that is a fact about the machine
    // or the process rather than about node, in node's order. `reportVersion`,
    // `nodejsVersion`, `componentVersions`, `release` and `commandLine`
    // describe the node binary and the format it writes, `threadId` is
    // `worker.c`'s and a build without threads has not got that unit, and
    // every other section is V8's or libuv's. Each is named in `omits`, so a
    // program reaching for one is told rather than handed `undefined`.
    //
    // `cwd` and the two glibc keys are optional because node leaves each out
    // rather than answering `undefined`: the first where the working
    // directory cannot be read, the others on a C library that is not glibc,
    // which is the test a program reading them is making.
    // `glibcVersionCompiler` is the glibc this runtime was compiled against,
    // as node's is the one node was.
    #[omits(reportVersion, threadId, commandLine, nodejsVersion, componentVersions, release, cpus, networkInterfaces)]
    ReportHeader {
        event: Str, trigger: Str, filename: (Null<Str>), dumpEventTime: Str,
        dumpEventTimeStamp: Str, processId: Num, cwd: (Opt<Str>),
        glibcVersionRuntime: (Opt<Str>), glibcVersionCompiler: (Opt<Str>),
        wordSize: Num, arch: Str, platform: Str, osName: Str, osRelease: Str,
        osVersion: Str, osMachine: Str, host: Str,
    }
    #[omits(javascriptStack, javascriptHeap, nativeStack, resourceUsage, uvthreadResourceUsage, libuv, workers, environmentVariables, userLimits, sharedObjects)]
    Report { header: (Rec<ReportHeader>) }

    // What `spawnSync` answers, under an encoding and without one. `error` is
    // there only where the child could not be started, which the presence
    // word says; the outputs are `null` for a descriptor that was not piped
    // and `undefined` where there was no child at all, both of them node's.
    SpawnSyncText {
        error: (Opt<Error>), status: (Null<Num>), signal: (Null<Str>),
        output: (Null<[(Null<Str>)]>), pid: Num,
        stdout: (Opt<(Null<Str>)>), stderr: (Opt<(Null<Str>)>)
    }
    SpawnSyncBytes {
        error: (Opt<Error>), status: (Null<Num>), signal: (Null<Str>),
        output: (Null<[(Null<Buffer>)]>), pid: Num,
        stdout: (Opt<(Null<Buffer>)>), stderr: (Opt<(Null<Buffer>)>)
    }

    // `os.userInfo()`. `shell` is `string | null` because that is what node
    // answers on a platform without one, and `@types/node` says so; on the
    // platforms this compiles for it is always a string.
    UserInfo { uid: Num, gid: Num, username: Str, homedir: Str, shell: (Null<Str>) }

    // What `ferrits:tui`'s `pollEvent` answers. Not node's, so nothing pins the
    // order but the printing this compiler does: `type` first is what a reader
    // of `console.log(e)` wants to see.
    //
    // `mods` is a bitmask rather than three booleans because a record holds
    // `Str`, `Num` and `Opt<Str>` and nothing else; `lib/@ferrits/tui/` is where it
    // becomes `ctrl`, `alt` and `shift`. For a key event `x` and `y` are zero
    // and for a resize so is everything but `type`: the new size is what
    // `width()` and `height()` answer, which termbox has already updated.
    TuiEvent { type: Str, name: Str, ch: Str, mods: Num, button: Str, x: Num, y: Num }

    // What a `FileHandle`'s positioned four answer: the count, and the buffer
    // the bytes went into or came out of. Node hands back the caller's own
    // object rather than a copy, so `(await fh.read(b, 0, 8, 0)).buffer === b`.
    //
    // Five records for four members because the field names differ with the
    // direction and the plural differs with the call, and `write` of a string
    // answers the string it wrote. A record is found by its name, so each
    // spelling is one of its own.
    // What `TextEncoder.encodeInto` answers: how much of the source was
    // consumed, in UTF-16 code units, and how many bytes went out.
    EncodeInto { read: Num, written: Num }

    FhRead { bytesRead: Num, buffer: Buffer }
    FhReadv { bytesRead: Num, buffers: [Buffer] }
    FhWrite { bytesWritten: Num, buffer: Buffer }
    FhWriteText { bytesWritten: Num, buffer: Str }
    FhWritev { bytesWritten: Num, buffers: [Buffer] }

    // `resolveSoa`, which answers one record rather than an array of them.
    //
    // `type` is here and is always `undefined`, which is not a guess: node's
    // `Object.keys` lists it and `console.log` prints `type: undefined` where
    // `JSON.stringify` omits it. `Mx` and `Srv` carry the string. That is
    // node's inconsistency rather than this one's, and leaving the field out
    // would have diverged in exactly the one printing that shows it.
    Soa {
        nsname: Str, hostmaster: Str, serial: Num, refresh: Num, retry: Num,
        expire: Num, minttl: Num, type: (Opt<Str>),
    }

    // What `StatementSync.columns` answers, one per result column. Four of the
    // five are null for a column that is an expression rather than a table's,
    // which is what `sqlite3_column_origin_name` and the three beside it say.
    StatementColumn {
        column: (Null<Str>), database: (Null<Str>), name: Str,
        table: (Null<Str>), type: (Null<Str>),
    }
}

/// The option bags a program fills and a lowering reads.
///
/// Not a record in the sense above. The runtime never sees one, so there is
/// no C struct for `abi-check` to hold it against, and its members are read
/// by emitted loads rather than by C at an offset. What it shares with a
/// record is why it needs a name: a member read as a value is a function, a
/// function's parameters are types, and the type of `styleText`'s third is a
/// layout, which is interned per program and cannot be written in a `'static`
/// table. `Rec<StyleTextOptions>` is how the line spells it, and `find`
/// answers either table.
///
/// Every member is optional, which is what makes one an options bag: `{}`,
/// `{ stream }` and `{ validateStream: false }` are all the one layout, and
/// the members are written here as the types they hold when they are there.
macro_rules! options {
    ($($name:ident { $($f:ident : $t:tt),* $(,)? })*) => {
        pub static OPTIONS: &[Record] = &[
            $(
                Record {
                    name: stringify!($name),
                    omits: &[],
                    fields: || vec![$(Field {
                        optional: true,
                        name: stringify!($f).into(),
                        ty: t!(&Ty::Void, $t).opt(),
                        repr: Repr::F64,
                    }),*],
                },
            )*
        ];
    };
}

options! {
    // `@types/node`'s own name for it. `stream` is the one stream this
    // compiler has a terminal behind: node takes any stream there, and every
    // other kind answers `isTTY` with nothing, which is a `styleText` that
    // colours on `FORCE_COLOR` alone.
    StyleTextOptions { validateStream: Bool, stream: Stdio }

    // What four of `node:fs`'s members take where one is held as a value:
    // the options its lowering reads, at the types it reads them at. An
    // option that decides a result type is not among them, a function having
    // one result, so `readdir` held as a value lists names.
    MkdirOptions { recursive: Bool, mode: Num }
    RmOptions { recursive: Bool, force: Bool }
    ReaddirOptions { recursive: Bool }
    CpOptions { recursive: Bool, force: Bool, errorOnExist: Bool }

    // `serve({ ... })`: the shape Bun's `serve` and `@hono/node-server`'s
    // take, so a fetch handler written for either is served unchanged.
    ServeOptions { port: Num, hostname: Str, fetch: (Fn(Request) -> (Await<Response>)), workers: Num }
}

/// Every record, checked against the C struct of the same name.
///
/// The two halves describe the same bytes and neither reads the other, which
/// is the situation `SHARED_LAYOUTS` exists for one rung down. What differs is
/// that this side computes its answer rather than declaring it: the layout is
/// a function of the field list, so there is nothing here to get out of step
/// with the table above, only with the C.
pub fn check(runtime_ir: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for r in RECORDS {
        let ours = match layout(r) {
            Ok(l) => l,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let want = format!("%struct.TsRec{} = type ", r.name);
        match runtime_ir.lines().find_map(|l| l.trim().strip_prefix(&want)) {
            None => problems.push(format!(
                "the record `{}` has no `TsRec{}` in the runtime; a record the \
                 runtime cannot build is one nothing can answer",
                r.name, r.name
            )),
            Some(theirs) if theirs.trim() != ours => problems.push(format!(
                "record `{}` is {ours} in the compiler and {} in the runtime. The \
                 layout is alphabetical by field name, which is not the order \
                 `src/api/record.rs` writes them in",
                r.name,
                theirs.trim()
            )),
            _ => {}
        }
    }
    problems
}

pub fn count() -> usize {
    RECORDS.len()
}

/// The record a field's type names, where it names one.
///
/// `Rec<CpuTimes>` in the table is `Ty::Class("@rec CpuTimes")` until a
/// program is being checked: a shape's id is interning order, so the type
/// cannot be written in a `'static` table at all. The marker carries a space,
/// which no class name can, so nothing a program declares collides with one.
pub fn nested(t: &Ty) -> Option<&str> {
    let Ty::Class(n) = t else { return None };
    n.strip_prefix("@rec ")
}

/// The record as a type, interned into whatever shape table the program is
/// building. Every `ret_from` rule answering a record goes through this, so
/// there is one place the field list is read from.
///
/// A field naming another record is interned first, innermost outwards, so
/// `os.cpus()` answers `{ model, speed, times: { user, ... } }` with both
/// halves in the program's own shape table.
pub fn ty(r: &mut dyn Ret, name: &str) -> Result<Ty, String> {
    interned_layout(r, name, false, &mut Vec::new())
}

/// The same, for a record standing for an object node made without a
/// prototype: `console.log` prints `[Object: null prototype]` in front of one,
/// and `columns()` answers a list of them.
///
/// Interned apart from the layout with
/// the same fields, which is what `Shape::null_proto` is for.
pub fn row_ty(r: &mut dyn Ret, name: &str) -> Result<Ty, String> {
    interned_layout(r, name, true, &mut Vec::new())
}

pub fn resolve(r: &mut dyn Ret, value: &Ty) -> Result<Ty, String> {
    map_records(value, &mut |name| interned_layout(r, name, false, &mut Vec::new()))
}

pub fn resolve_interned(shapes: &[crate::infer::Shape], value: &Ty) -> Option<Ty> {
    map_records(value, &mut |name| interned(shapes, name).ok_or(())).ok()
}

fn map_records<E>(value: &Ty, resolve: &mut impl FnMut(&str) -> Result<Ty, E>) -> Result<Ty, E> {
    if let Some(name) = nested(value) { return resolve(name); }
    let mut value = value.clone();
    match &mut value {
        Ty::Array(inner) | Ty::Opt(inner, _) | Ty::Dict(inner) | Ty::Set(inner)
        | Ty::Promise(inner) | Ty::Iter(inner) | Ty::ArrayMin(inner, _) | Ty::RowIter(inner)
        | Ty::PgStatement(inner) | Ty::Statement(inner) | Ty::Gen(inner, ..) | Ty::AsyncGen(inner)
        | Ty::AsyncLocalStorage(inner)
        | Ty::PortEvent(inner)
        | Ty::ReadableStream(inner)
        | Ty::StreamReader(inner) | Ty::StreamController(inner) | Ty::WritableStream(inner)
        | Ty::StreamWriter(inner) | Ty::TransformController(inner) | Ty::Awaitable(inner)
        | Ty::Group(inner) => *Arc::make_mut(inner) = map_records(inner, resolve)?,
        Ty::Map(left, right) | Ty::Worker(left, right) | Ty::MessagePort(left, right)
        | Ty::MessageChannel(left, right) | Ty::TransformStream(left, right)
        | Ty::Indexed { object: left, value: right } => {
            *Arc::make_mut(left) = map_records(left, resolve)?;
            *Arc::make_mut(right) = map_records(right, resolve)?;
        }
        Ty::Tuple(items) => {
            for item in items.iter_mut() { *item = map_records(item, resolve)?; }
        }
        Ty::OpenTuple(o) => {
            let o = Arc::make_mut(o);
            o.array = map_records(&o.array, resolve)?;
            for item in o.head.iter_mut() { *item = map_records(item, resolve)?; }
            o.rest = map_records(&o.rest, resolve)?;
        }
        Ty::Fn(function) => {
            for param in &mut Arc::make_mut(function).params { *param = map_records(param, resolve)?; }
            Arc::make_mut(function).ret = map_records(&function.ret, resolve)?;
            if let Some(this) = &mut Arc::make_mut(function).this_param { *Arc::make_mut(this) = map_records(this, resolve)?; }
        }
        _ => {}
    }
    Ok(value)
}

fn interned_layout(r: &mut dyn Ret, name: &str, null_proto: bool, active: &mut Vec<String>) -> Result<Ty, String> {
    let Some(rec) = find(name) else {
        return Err(format!("there is no record named `{name}`"));
    };
    if active.iter().any(|entry| entry == name) {
        return Err(format!("runtime record `{name}` recursively refers to itself"));
    }
    active.push(name.to_string());
    let result = (|| {
        let mut fields = (rec.fields)();
        for field in &mut fields {
            field.ty = map_records(&field.ty, &mut |inner| interned_layout(r, inner, false, active))?;
        }
        Ok(Ty::Shape(if null_proto {
            r.intern_row(fields)
        } else if is_options(name) {
            // The layout a type literal with these members is, and no other:
            // a value of another layout that has what it reads is passed
            // through a view of it, which a record's fixed offsets rule out.
            r.intern_spelled(fields)
        } else {
            r.intern_record(name, fields)
        }))
    })();
    active.pop();
    result
}

fn is_options(name: &str) -> bool {
    OPTIONS.iter().any(|o| o.name == name)
}

/// The record's type in a program that has already been checked.
///
/// Interning is the checker's job and it has already run: the builder must
/// find the shape that was made rather than make a second one, because a
/// second one would have a different id and the values would not be the same
/// type. Matched on the field list, which is what interning keys on.
pub fn interned(shapes: &[crate::infer::Shape], name: &str) -> Option<Ty> {
    interned_active(shapes, name, &mut Vec::new())
}

fn interned_active(shapes: &[crate::infer::Shape], name: &str, active: &mut Vec<String>) -> Option<Ty> {
    let rec = find(name)?;
    if active.iter().any(|entry| entry == name) { return None; }
    active.push(name.to_string());
    let mut want = layout_fields(rec);
    // Innermost first, for the same reason `ty` interns that way: a nested
    // field's type is the shape the checker made for it, so the outer one
    // cannot be matched until the inner one has been found.
    for f in &mut want {
        let resolved = map_records(&f.ty, &mut |inner| interned_active(shapes, inner, active).ok_or(()));
        match resolved {
            Ok(ty) => f.ty = ty,
            Err(()) => { active.pop(); return None; }
        }
    }
    active.pop();
    let matches = |sh: &crate::infer::Shape| {
        sh.fields.len() == want.len()
            && sh.fields.iter().zip(&want).all(|(a, b)| a.name == b.name && a.ty == b.ty)
    };
    // An options bag has no name to be found by, so it is found by the whole
    // of what interning keyed it on, which no second layout shares.
    if is_options(name) {
        return shapes.iter().position(|sh| {
            matches(sh)
                && sh.fields.iter().zip(&want).all(|(a, b)| a.optional == b.optional)
                && !sh.iface
                && !sh.null_proto
                && sh.brands.is_empty()
                && sh.index_value.is_none()
                && !sh.name.as_deref().is_some_and(|n| n.starts_with("@rec "))
        }).map(|i| Ty::Shape(i as u32));
    }
    let canonical = format!("@rec {name}");
    shapes.iter().position(|sh| sh.name.as_deref() == Some(canonical.as_str()) && matches(sh))
    .or_else(|| shapes.iter().position(|sh| sh.name.as_deref() == Some(canonical.as_str())))
    .or_else(|| shapes.iter().position(matches))
    .map(|i| Ty::Shape(i as u32))
}

pub fn find(name: &str) -> Option<&'static Record> {
    RECORDS.iter().chain(OPTIONS).find(|r| r.name == name)
}

/// The record a layout is, where the runtime laid it out, and its layout.
fn of_layout<'s>(shapes: &'s [crate::infer::Shape], t: &Ty) -> Option<(&'static Record, &'s crate::infer::Shape)> {
    let (Ty::Shape(i) | Ty::Iface(i)) = t.inner() else { return None };
    let shape = shapes.get(*i as usize)?;
    find(shape.name.as_deref()?.strip_prefix("@rec ")?).map(|record| (record, shape))
}

/// Whether a value of this type is a record that leaves `name` out of what
/// node answers.
pub fn omits(shapes: &[crate::infer::Shape], got: &Ty, name: &str) -> bool {
    of_layout(shapes, got).is_some_and(|(record, _)| record.omits.contains(&name))
}

/// The member `want` names that a record in `got` leaves out, as the sentence
/// a program is told, looking through the records the record holds.
pub fn left_out(shapes: &[crate::infer::Shape], got: &Ty, want: &Ty) -> Option<String> {
    let (record, have) = of_layout(shapes, got)?;
    let (Ty::Shape(j) | Ty::Iface(j)) = want.inner() else { return None };
    shapes.get(*j as usize)?.fields.iter().find_map(|f| {
        if record.omits.contains(&f.name.as_str()) {
            return Some(format!(
                "`{}` is in node's answer and is not built: what is answered here is \
                 the part of node's that is true of a compiled program, and this \
                 member is not in it",
                f.name
            ));
        }
        have.field(&f.name).and_then(|(_, held)| left_out(shapes, &held.ty, &f.ty))
    })
}

/// The fields in layout order, which is alphabetical by name and is not the
/// order they are declared in.
pub fn layout_fields(r: &Record) -> Vec<Field> {
    let mut fs = (r.fields)();
    fs.sort_by(|a, b| a.name.cmp(&b.name));
    fs
}

/// The LLVM type the emitter gives this record, computed from the field list
/// alone. `abi-check` compares it against the C struct of the same name.
///
/// `Err` names a field type a record may not hold. The set is deliberately
/// short: a record is a fixed layout the runtime writes by hand, and a field
/// whose width or counting is not obvious from its type is one the check
/// cannot speak for.
pub fn layout(r: &Record) -> Result<String, String> {
    let mut parts = Vec::new();
    for f in layout_fields(r) {
        parts.push(match &f.ty {
            Ty::Num => "double",
            // A boolean, which the shape the emitter lays out holds as an
            // `i1` and which takes a byte in a struct. The C side writes a
            // `bool`, which clang types `i8`, so the field starts at the same
            // offset and the pointer after it lands on the same boundary on
            // every target: a word here agreed with the `i1` on x86-64 by
            // padding alone and disagreed on wasm32, where the pointer after
            // it sat eight bytes past where the program read it.
            //
            // It has to be a boolean rather than a number because node prints
            // `true` for `isWordLike`, and it needed a representation of its
            // own because at `Repr::F64` a `1.0` is the bits
            // `3ff0000000000000`, whose low bit is clear.
            Ty::Bool => "i8",
            Ty::Str => "ptr",
            // A `string | undefined` is the string's pointer or a null one, so
            // it is the same slot and the same counting: the pair the compiler
            // emits for the shape releases a null without touching it. An
            // optional number is not this, being a double with a reserved NaN,
            // and is left out until something needs one.
            Ty::Opt(inner, _) if **inner == Ty::Str => "ptr",
            // A `number | null`, which is the double with the reserved NaN
            // `tsi_opt_num_null` answers: no counting, one word.
            Ty::Opt(inner, _) if **inner == Ty::Num => "double",
            // An array that may be absent, and the runtime's `Error`, which it
            // builds and releases through the table the program's own `Error`
            // layout hands it at startup. A null pointer is `undefined` for
            // either and `tsi_null` is `null`.
            Ty::Opt(inner, _) if matches!(**inner, Ty::Array(_) | Ty::TypedArray(_)) => "ptr",
            Ty::Opt(inner, _) if matches!(&**inner, Ty::Class(c) if c == "Error") => "ptr",
            Ty::Opt(inner, _) if crate::ty::builtin(inner).is_some() => "ptr",
            Ty::Opt(inner, _) if nested(inner).is_some_and(|n| find(n).is_some()) => "ptr",
            // Another record, which is a pointer to its own layout. The name
            // has to be one the table holds, or the C struct this is checked
            // against describes something nothing can build.
            t if nested(t).is_some_and(|n| find(n).is_some()) => "ptr",
            // A builtin object, which is a counted pointer like any other and
            // whose release comes from the one row that also holds its
            // surface. `CryptoKeyPair` is what wanted this: `generateKey`
            // answers two keys and node's shape is the object holding them.
            t if crate::ty::builtin(t).is_some() => "ptr",
            // The two ends of a port, which carry what crosses and so are not
            // in that table.
            Ty::Worker(..) | Ty::MessagePort(..) | Ty::MessageChannel(..) | Ty::PortEvent(_) => "ptr",
            // An array, at any element type, and a typed array at any width.
            // Both are a `TsArray *` and both release through `ts_array_drop`,
            // which is one rule whatever they hold: the payload's own
            // operations travel on the array rather than in the layout.
            // `FileHandle.read` is what wanted this, node handing the caller's
            // own buffer back beside the count.
            Ty::Array(_) | Ty::TypedArray(_) | Ty::Dict(_) => "ptr",
            other => {
                return Err(format!(
                    "`{}.{}` is a {other}, which a record may not hold: only a \
                     number, a string, an optional string, an array, a builtin \
                     object and another record have a width and a counting rule \
                     the C side can be checked against",
                    r.name, f.name
                ))
            }
        });
    }
    // The presence word, after the fields and for the reason `emit.rs` puts it
    // there: a record with a field that may be undefined records which of its
    // keys were written, so `Object.keys` can leave one out rather than answer
    // it as `undefined`. The runtime writes the word itself for those, this
    // being the one kind of record it builds a bit of rather than only slots.
    parts.extend(std::iter::repeat_n("i32", crate::infer::presence_words(&layout_fields(r)) as usize));
    Ok(format!("{{ {} }}", parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infer::Shape;
    use crate::ty::{FnTy, Nullish, TupleTy};

    fn marker(name: &str) -> Ty { Ty::Class(format!("@rec {name}")) }

    #[test]
    fn canonical_lookup_resolves_nested_records_and_arrays() {
        let fields = layout_fields(find("CpuTimes").unwrap());
        let mut shapes = vec![
            Shape { fields: fields.clone(), ..Default::default() },
            Shape { name: Some("@rec CpuTimes".into()), fields, ..Default::default() },
        ];
        assert_eq!(interned(&shapes, "CpuTimes"), Some(Ty::Shape(1)));
        let fields = layout_fields(find("CpuInfo").unwrap()).into_iter().map(|mut field| {
            field.ty = resolve_interned(&shapes, &field.ty).unwrap();
            field
        }).collect();
        shapes.push(Shape { name: Some("@rec CpuInfo".into()), fields, ..Default::default() });
        let source = Ty::Array(Arc::new(marker("CpuInfo").opt_with(Nullish::NULL)));
        let expected = Ty::Array(Arc::new(Ty::Shape(2).opt_with(Nullish::NULL)));
        assert_eq!(resolve_interned(&shapes, &source), Some(expected));
        assert!(shapes[1].fields.iter().all(|field| field.repr == Repr::F64));
        assert_eq!(shapes[2].fields.iter().find(|field| field.name == "times").unwrap().ty, Ty::Shape(1));
    }

    #[test]
    fn mapping_preserves_tuple_optionality_and_function_metadata() {
        let mut tuple = TupleTy::required(vec![marker("CpuTimes")]);
        tuple.push(Ty::Promise(Arc::new(marker("CpuInfo"))), true);
        let mut function = FnTy::with_rest(vec![Ty::Tuple(tuple)], marker("CpuUsage"), 0, true);
        function.this_param = Some(Arc::new(marker("Elu")));
        function.properties = Some(31);
        function.overloads = Some(41);
        function.any = true;
        let mapped = map_records(&Ty::Fn(Arc::new(function)), &mut |name| -> Result<Ty, ()> {
            Ok(Ty::Shape(match name {
                "CpuTimes" => 1, "CpuInfo" => 2, "CpuUsage" => 3, "Elu" => 4,
                _ => return Err(()),
            }))
        }).unwrap();
        let Ty::Fn(function) = mapped else { panic!("expected a function") };
        let Ty::Tuple(tuple) = &function.params[0] else { panic!("expected a rest tuple") };
        assert_eq!(tuple.required_count(), 1);
        assert_eq!(tuple[0], Ty::Shape(1));
        assert_eq!(tuple[1], Ty::Promise(Arc::new(Ty::Shape(2))));
        assert_eq!(function.ret, Ty::Shape(3));
        assert_eq!(function.this_param, Some(Arc::new(Ty::Shape(4))));
        assert!(function.rest && function.any);
        assert_eq!(function.min_args, 0);
        assert_eq!(function.properties, Some(31));
        assert_eq!(function.overloads, Some(41));
    }

    #[test]
    fn missing_and_recursive_records_do_not_become_plain_classes() {
        let missing = Ty::Array(Arc::new(marker("MissingRecord")));
        assert_eq!(resolve_interned(&[], &missing), None);
        assert_eq!(resolve_interned(&[], &marker("CpuTimes")), None);
        let ordinary = Ty::Array(Arc::new(Ty::Class("Salama".into())));
        assert_eq!(resolve_interned(&[], &ordinary), Some(ordinary));
        let mut active = vec!["CpuInfo".into()];
        assert_eq!(interned_active(&[], "CpuInfo", &mut active), None);
        assert_eq!(active, ["CpuInfo"]);
    }

    #[test]
    fn options_are_found_by_their_whole_key() {
        let fields = layout_fields(find("StyleTextOptions").unwrap());
        assert!(fields.iter().all(|field| field.optional && field.ty.is_opt()));
        let required = fields.iter().cloned().map(|mut field| {
            field.optional = false;
            field
        }).collect();
        let shapes = vec![
            Shape { fields: required, ..Default::default() },
            Shape { fields: fields.clone(), null_proto: true, ..Default::default() },
            Shape { fields: fields.clone(), iface: true, ..Default::default() },
            Shape { name: Some("@rec StyleTextOptions".into()), fields: fields.clone(), ..Default::default() },
            Shape { fields, ..Default::default() },
        ];
        assert_eq!(interned(&shapes, "StyleTextOptions"), Some(Ty::Shape(4)));
        assert_eq!(interned(&shapes[..4], "StyleTextOptions"), None);
        assert!(RECORDS.iter().all(|record| record.name != "StyleTextOptions"));
    }

    #[test]
    fn nullable_nested_record_has_pointer_layout() {
        let record = Record {
            name: "NullableNested",
            omits: &[],
            fields: || vec![Field {
                name: "times".into(), ty: marker("CpuTimes").opt_with(Nullish::NULL),
                optional: false, repr: Repr::F64,
            }],
        };
        assert_eq!(layout(&record).unwrap(), "{ ptr }");
    }
}
