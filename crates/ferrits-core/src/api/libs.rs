//! The surfaces that are TypeScript rather than a table, under `lib/`, which
//! is two different things.
//!
//! `lib/@ferrits/` holds this project's own packages: `@ferrits/tui` and
//! `@ferrits/raylib`, each an npm package with a `package.json` whose `exports`
//! names its entry points. They are packed into this binary beside the
//! runtime and unpacked with it, and `lib/` is laid out the way
//! `node_modules` is so the resolver can be handed it as one more place to
//! look, after the project's own `node_modules`. A program that installed
//! `@ferrits/tui`, published or linked from a workspace, gets that copy by
//! the ordinary rules; one that installed nothing gets the embedded copy.
//! `ferrits:<name>` is how a program spells `@ferrits/<name>`, and that is
//! the whole of the rule: no table says which subpaths exist, the package
//! does, and a name no package answers falls through to the table of
//! C-backed surfaces under the same prefix, `ferrits:parallel` and
//! `ferrits:raylib/raw/*`.
//!
//! `lib/node/` and `lib/global/` are not packages. They are the source
//! behind builtins that happen to be written in TypeScript: `node:test`,
//! `node:timers/promises`, `node:stream/consumers` and the `Temporal`
//! global, each a data structure rather than a syscall and so a file rather
//! than a line per method. A `node:` name never reaches the resolver, the
//! same as `node:fs` does not; the registry below says which of them a file
//! implements, the way `MODULES` says which a table implements.

use std::path::Path;
use std::sync::OnceLock;

/// Node's modules whose implementation is a file under `lib/node/`, by the
/// specifier a program writes.
///
/// `test` carries the prefix because node's
/// does: `require("test")` is `MODULE_NOT_FOUND` there, so the bare name
/// stays a program's own. `timers/promises` and `stream/consumers` take the
/// bare spelling as well, because node resolves those without it.
pub static NODE_SOURCES: &[(&str, &str)] = &[
    ("node:test", "lib/node/test/index.ts"),
    ("node:test/reporters", "lib/node/test/reporters.ts"),
    ("node:punycode", "lib/node/punycode.ts"),
    ("punycode", "lib/node/punycode.ts"),
    ("node:path/win32", "lib/node/path/win32.ts"),
    ("path/win32", "lib/node/path/win32.ts"),
    ("node:timers/promises", "lib/node/timers/promises.ts"),
    ("timers/promises", "lib/node/timers/promises.ts"),
    ("node:stream/consumers", "lib/node/stream/consumers.ts"),
    ("stream/consumers", "lib/node/stream/consumers.ts"),
    ("node:events", "lib/node/events.ts"),
    ("events", "lib/node/events.ts"),
    ("node:stream", "lib/node/stream.ts"),
    ("stream", "lib/node/stream.ts"),
    ("node:stream/promises", "lib/node/stream/promises.ts"),
    ("stream/promises", "lib/node/stream/promises.ts"),
    ("node:zlib", "lib/node/zlib.ts"),
    ("zlib", "lib/node/zlib.ts"),
    ("node:net", "lib/node/net.ts"),
    ("net", "lib/node/net.ts"),
    ("node:http", "lib/node/http.ts"),
    ("http", "lib/node/http.ts"),
    ("node:tls", "lib/node/tls.ts"),
    ("tls", "lib/node/tls.ts"),
    ("node:https", "lib/node/https.ts"),
    ("https", "lib/node/https.ts"),
    ("node:http2", "lib/node/http2.ts"),
    ("http2", "lib/node/http2.ts"),
    // node's own is behind `--experimental-quic` and only ever prefixed.
    ("node:quic", "lib/node/quic.ts"),
    ("node:diagnostics_channel", "lib/node/diagnostics_channel.ts"),
    ("diagnostics_channel", "lib/node/diagnostics_channel.ts"),
    ("node:querystring", "lib/node/querystring.ts"),
    ("querystring", "lib/node/querystring.ts"),
    ("node:domain", "lib/node/domain.ts"),
    ("domain", "lib/node/domain.ts"),
    // Prefix-only in Node (`isBuiltin("sea") === false`, `isBuiltin("vfs") === false`).
    ("node:sea", "lib/node/sea.ts"),
    ("node:vfs", "lib/node/vfs.ts"),
    ("node:trace_events", "lib/node/trace_events.ts"),
    ("trace_events", "lib/node/trace_events.ts"),
    ("node:cluster", "lib/node/cluster.ts"),
    ("cluster", "lib/node/cluster.ts"),
];

/// The node modules that are a table and a file over it.
///
/// The file answers the names it declares itself and the table every other,
/// which is node's own `lib/fs.js` over `internalBinding("fs")`. The module
/// stays the table's to every pass, so what node's special cases and the
/// table's lowering rules know about `fs` holds; the file reaches the table
/// under `ferrits:internal/<module>`, which nothing outside `lib/` can name.
pub static NODE_OVERLAYS: &[(&str, &str)] = &[
    ("fs", "lib/node/fs.ts"),
    ("fs/promises", "lib/node/fs/promises.ts"),
    ("child_process", "lib/node/child_process.ts"),
    ("timers", "lib/node/timers.ts"),
    ("util", "lib/node/util.ts"),
    ("os", "lib/node/os.ts"),
    ("dns", "lib/node/dns.ts"),
    ("dns/promises", "lib/node/dns/promises.ts"),
    ("module", "lib/node/module.ts"),
    ("perf_hooks", "lib/node/perf_hooks.ts"),
    ("url", "lib/node/url.ts"),
    ("path", "lib/node/path.ts"),
    ("async_hooks", "lib/node/async_hooks.ts"),
    ("assert", "lib/node/assert.ts"),
    ("assert.strict", "lib/node/assert/strict.ts"),
    ("buffer", "lib/node/buffer.ts"),
    ("crypto", "lib/node/crypto.ts"),
    ("stream/web", "lib/node/stream/web.ts"),
    ("readline/promises", "lib/node/readline/promises.ts"),
    ("readline", "lib/node/readline.ts"),
    ("console", "lib/node/console.ts"),
    ("worker_threads", "lib/node/worker_threads.ts"),
    ("net/promises", "lib/node/net/promises.ts"),
    ("sqlite", "lib/node/sqlite.ts"),
];

pub fn node_overlay(module: &str) -> Option<&'static str> {
    NODE_OVERLAYS.iter().find(|(m, _)| *m == module).map(|(_, f)| *f)
}

/// The file under `lib/node/` a builtin module is, whole or over its table.
pub fn node_file(module: &str) -> Option<&'static str> {
    node_source(&format!("node:{module}")).or_else(|| node_overlay(module))
}

/// The key a file's dependency on a module's overlay is filed under, which no
/// program can write as a specifier.
pub fn overlay_key(module: &str) -> String {
    format!("\0overlay:{module}")
}

/// The globals whose implementation is a file under `lib/global/`.
///
/// A file naming one of these gets the module as a dependency it did not
/// write. What the name then means is what the file exports: a file that
/// exports a binding of the global's own name makes the global that binding,
/// which is `navigator` and every WebGPU constant namespace, and one that
/// does not makes it a namespace over the file's exports, which is
/// `Temporal`. `bind_globals` in `infer/decl.rs` is where the two part.
///
/// `Temporal` gets no specifier beside it: a `ferrits:temporal` would claim a
/// name of the standard's under a prefix that means the opposite. WebGPU has
/// `ferrits:webgpu` because the package is this project's and the globals are
/// the specification's, and they are one implementation either way.
pub static GLOBAL_SOURCES: &[(&str, &str)] = &[
    ("Temporal", "lib/global/temporal/index.ts"),
    ("DisposableStack", "lib/global/disposable.ts"),
    ("AsyncDisposableStack", "lib/global/disposable.ts"),
    ("ServerSentEvents", "lib/global/sse.ts"),
    ("EventSource", "lib/global/eventsource.ts"),
    ("URLPattern", "lib/global/urlpattern.ts"),
    ("BroadcastChannel", "lib/global/broadcast_channel.ts"),
    ("ByteLengthQueuingStrategy", "lib/global/web_parity.ts"),
    ("CountQueuingStrategy", "lib/global/web_parity.ts"),
    ("Storage", "lib/global/web_parity.ts"),
    ("localStorage", "lib/global/web_parity.ts"),
    ("sessionStorage", "lib/global/web_parity.ts"),
    ("QuotaExceededError", "lib/global/web_parity.ts"),
    ("PerformanceEntry", "lib/global/web_parity.ts"),
    ("PerformanceMark", "lib/global/web_parity.ts"),
    ("PerformanceMeasure", "lib/global/web_parity.ts"),
    ("PerformanceObserver", "lib/global/web_parity.ts"),
    ("PerformanceObserverEntryList", "lib/global/web_parity.ts"),
    ("PerformanceResourceTiming", "lib/global/web_parity.ts"),
    ("requestAnimationFrame", "lib/global/raf.ts"),
    ("cancelAnimationFrame", "lib/global/raf.ts"),
    ("FrameRequestCallback", "lib/global/raf.ts"),
    ("Image", "lib/global/dom_compat.ts"),
    ("DOMParser", "lib/global/dom_compat.ts"),
    ("FileReader", "lib/global/dom_compat.ts"),
    ("WebGLRenderingContext", "lib/global/dom_compat.ts"),
    ("document", "lib/global/dom_compat.ts"),
    ("window", "lib/global/dom_compat.ts"),
    // WebCodecs, which a page has on the global object and node does not.
    // `ferrits:webcodecs` is the same classes under a specifier.
    ("AudioData", "lib/global/webcodecs/index.ts"),
    ("AudioDecoder", "lib/global/webcodecs/index.ts"),
    ("AudioEncoder", "lib/global/webcodecs/index.ts"),
    ("AacBitstreamFormat", "lib/global/webcodecs/index.ts"),
    ("AacEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("AudioEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("AudioEncoderInit", "lib/global/webcodecs/index.ts"),
    ("AudioEncoderSupport", "lib/global/webcodecs/index.ts"),
    ("BitrateMode", "lib/global/webcodecs/index.ts"),
    ("EncodedAudioChunkMetadata", "lib/global/webcodecs/index.ts"),
    ("FlacEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("OpusApplication", "lib/global/webcodecs/index.ts"),
    ("OpusBitstreamFormat", "lib/global/webcodecs/index.ts"),
    ("OpusEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("OpusSignal", "lib/global/webcodecs/index.ts"),
    ("AudioDecoderConfig", "lib/global/webcodecs/index.ts"),
    ("AudioDecoderInit", "lib/global/webcodecs/index.ts"),
    ("AudioDecoderSupport", "lib/global/webcodecs/index.ts"),
    ("CodecState", "lib/global/webcodecs/index.ts"),
    ("WebCodecsErrorCallback", "lib/global/webcodecs/index.ts"),
    ("EncodedAudioChunk", "lib/global/webcodecs/index.ts"),
    ("EncodedVideoChunk", "lib/global/webcodecs/index.ts"),
    ("AllowSharedBufferSource", "lib/global/webcodecs/index.ts"),
    ("AudioDataCopyToOptions", "lib/global/webcodecs/index.ts"),
    ("AudioDataInit", "lib/global/webcodecs/index.ts"),
    ("AudioSampleFormat", "lib/global/webcodecs/index.ts"),
    ("EncodedAudioChunkInit", "lib/global/webcodecs/index.ts"),
    ("EncodedAudioChunkType", "lib/global/webcodecs/index.ts"),
    ("EncodedVideoChunkInit", "lib/global/webcodecs/index.ts"),
    ("EncodedVideoChunkType", "lib/global/webcodecs/index.ts"),
    ("VideoColorSpace", "lib/global/webcodecs/index.ts"),
    ("VideoFrame", "lib/global/webcodecs/index.ts"),
    ("AlphaOption", "lib/global/webcodecs/index.ts"),
    ("PlaneLayout", "lib/global/webcodecs/index.ts"),
    ("VideoColorPrimaries", "lib/global/webcodecs/index.ts"),
    ("VideoColorSpaceInit", "lib/global/webcodecs/index.ts"),
    ("VideoFrameBufferInit", "lib/global/webcodecs/index.ts"),
    ("VideoFrameCopyToOptions", "lib/global/webcodecs/index.ts"),
    ("VideoFrameInit", "lib/global/webcodecs/index.ts"),
    ("VideoFrameMetadata", "lib/global/webcodecs/index.ts"),
    ("VideoMatrixCoefficients", "lib/global/webcodecs/index.ts"),
    ("VideoPixelFormat", "lib/global/webcodecs/index.ts"),
    ("VideoTransferCharacteristics", "lib/global/webcodecs/index.ts"),
    ("PredefinedColorSpace", "lib/global/webcodecs/index.ts"),
    ("VideoDecoder", "lib/global/webcodecs/index.ts"),
    ("HardwareAcceleration", "lib/global/webcodecs/index.ts"),
    ("VideoDecoderConfig", "lib/global/webcodecs/index.ts"),
    ("VideoDecoderInit", "lib/global/webcodecs/index.ts"),
    ("VideoDecoderSupport", "lib/global/webcodecs/index.ts"),
    ("VideoFrameOutputCallback", "lib/global/webcodecs/index.ts"),
    ("VideoEncoder", "lib/global/webcodecs/index.ts"),
    ("AvcBitstreamFormat", "lib/global/webcodecs/index.ts"),
    ("AvcEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("EncodedVideoChunkMetadata", "lib/global/webcodecs/index.ts"),
    ("EncodedVideoChunkOutputCallback", "lib/global/webcodecs/index.ts"),
    ("HevcBitstreamFormat", "lib/global/webcodecs/index.ts"),
    ("HevcEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("LatencyMode", "lib/global/webcodecs/index.ts"),
    ("SvcOutputMetadata", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderBitrateMode", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderConfig", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderEncodeOptions", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderEncodeOptionsForAv1", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderEncodeOptionsForAvc", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderEncodeOptionsForHevc", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderEncodeOptionsForVp9", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderInit", "lib/global/webcodecs/index.ts"),
    ("VideoEncoderSupport", "lib/global/webcodecs/index.ts"),
    ("ImageDecoder", "lib/global/webcodecs/index.ts"),
    ("ImageTrack", "lib/global/webcodecs/index.ts"),
    ("ImageTrackList", "lib/global/webcodecs/index.ts"),
    ("ImageBufferSource", "lib/global/webcodecs/index.ts"),
    ("ImageDecodeOptions", "lib/global/webcodecs/index.ts"),
    ("ImageDecodeResult", "lib/global/webcodecs/index.ts"),
    ("ImageDecoderInit", "lib/global/webcodecs/index.ts"),
    // Web Hardware APIs (`ferrits:hardware`: WebSerial, WebMIDI, WebHID, WebUSB, Web Bluetooth).
    ("Serial", "lib/global/hardware/index.ts"),
    ("SerialPort", "lib/global/hardware/index.ts"),
    ("MIDIAccess", "lib/global/hardware/index.ts"),
    ("MIDIPort", "lib/global/hardware/index.ts"),
    ("MIDIInput", "lib/global/hardware/index.ts"),
    ("MIDIOutput", "lib/global/hardware/index.ts"),
    ("MIDIMessageEvent", "lib/global/hardware/index.ts"),
    ("MIDIConnectionEvent", "lib/global/hardware/index.ts"),
    ("HID", "lib/global/hardware/index.ts"),
    ("HIDDevice", "lib/global/hardware/index.ts"),
    ("HIDInputReportEvent", "lib/global/hardware/index.ts"),
    ("HIDConnectionEvent", "lib/global/hardware/index.ts"),
    ("USB", "lib/global/hardware/index.ts"),
    ("USBDevice", "lib/global/hardware/index.ts"),
    ("USBConfiguration", "lib/global/hardware/index.ts"),
    ("USBInterface", "lib/global/hardware/index.ts"),
    ("USBAlternateInterface", "lib/global/hardware/index.ts"),
    ("USBEndpoint", "lib/global/hardware/index.ts"),
    ("USBConnectionEvent", "lib/global/hardware/index.ts"),
    ("USBInTransferResult", "lib/global/hardware/index.ts"),
    ("USBOutTransferResult", "lib/global/hardware/index.ts"),
    ("Bluetooth", "lib/global/hardware/index.ts"),
    ("BluetoothDevice", "lib/global/hardware/index.ts"),
    ("BluetoothRemoteGATTServer", "lib/global/hardware/index.ts"),
    ("BluetoothRemoteGATTService", "lib/global/hardware/index.ts"),
    ("BluetoothRemoteGATTCharacteristic", "lib/global/hardware/index.ts"),
    ("BluetoothRemoteGATTDescriptor", "lib/global/hardware/index.ts"),
    ("BluetoothUUID", "lib/global/hardware/index.ts"),
    // Media Capture & Streams + MediaRecorder (`ferrits:media`).
    ("MediaStream", "lib/global/media/index.ts"),
    ("MediaStreamTrack", "lib/global/media/index.ts"),
    ("MediaStreamTrackEvent", "lib/global/media/index.ts"),
    ("MediaDeviceInfo", "lib/global/media/index.ts"),
    ("MediaDevices", "lib/global/media/index.ts"),
    ("MediaRecorder", "lib/global/media/index.ts"),
    ("BlobEvent", "lib/global/media/index.ts"),
    ("MediaStreamTrackProcessor", "lib/global/media/index.ts"),
    ("MediaStreamTrackGenerator", "lib/global/media/index.ts"),
    ("CanvasCaptureMediaStreamTrack", "lib/global/media/index.ts"),
    // Web Audio, which a page has on the global object and node does not
    // have at all. `ferrits:audio` is the same classes under a specifier.
    ("AnalyserNode", "lib/global/webaudio/index.ts"),
    ("AudioBuffer", "lib/global/webaudio/index.ts"),
    ("AudioBufferSourceNode", "lib/global/webaudio/index.ts"),
    ("AudioContext", "lib/global/webaudio/index.ts"),
    ("AudioDestinationNode", "lib/global/webaudio/index.ts"),
    ("AudioListener", "lib/global/webaudio/index.ts"),
    ("AudioNode", "lib/global/webaudio/index.ts"),
    ("AudioParam", "lib/global/webaudio/index.ts"),
    ("AudioParamMap", "lib/global/webaudio/index.ts"),
    ("AudioPlaybackStats", "lib/global/webaudio/index.ts"),
    ("AudioWorklet", "lib/global/webaudio/index.ts"),
    ("AudioWorkletNode", "lib/global/webaudio/index.ts"),
    ("AudioWorkletNodeOptions", "lib/global/webaudio/index.ts"),
    ("AudioProcessingEvent", "lib/global/webaudio/index.ts"),
    ("AudioScheduledSourceNode", "lib/global/webaudio/index.ts"),
    ("AudioSinkInfo", "lib/global/webaudio/index.ts"),
    ("BaseAudioContext", "lib/global/webaudio/index.ts"),
    ("BiquadFilterNode", "lib/global/webaudio/index.ts"),
    ("ChannelMergerNode", "lib/global/webaudio/index.ts"),
    ("ChannelSplitterNode", "lib/global/webaudio/index.ts"),
    ("ConstantSourceNode", "lib/global/webaudio/index.ts"),
    ("ConvolverNode", "lib/global/webaudio/index.ts"),
    ("DelayNode", "lib/global/webaudio/index.ts"),
    ("DynamicsCompressorNode", "lib/global/webaudio/index.ts"),
    ("GainNode", "lib/global/webaudio/index.ts"),
    ("IIRFilterNode", "lib/global/webaudio/index.ts"),
    ("MediaElementAudioSourceNode", "lib/global/webaudio/index.ts"),
    ("MediaStreamAudioDestinationNode", "lib/global/webaudio/index.ts"),
    ("MediaStreamAudioSourceNode", "lib/global/webaudio/index.ts"),
    ("MediaStreamTrackAudioSourceNode", "lib/global/webaudio/index.ts"),
    ("OfflineAudioCompletionEvent", "lib/global/webaudio/index.ts"),
    ("OfflineAudioContext", "lib/global/webaudio/index.ts"),
    ("OscillatorNode", "lib/global/webaudio/index.ts"),
    ("PannerNode", "lib/global/webaudio/index.ts"),
    ("PeriodicWave", "lib/global/webaudio/index.ts"),
    ("ScriptProcessorNode", "lib/global/webaudio/index.ts"),
    ("StereoPannerNode", "lib/global/webaudio/index.ts"),
    ("WaveShaperNode", "lib/global/webaudio/index.ts"),
    ("AnalyserOptions", "lib/global/webaudio/index.ts"),
    ("AudioBufferOptions", "lib/global/webaudio/index.ts"),
    ("AudioBufferSourceOptions", "lib/global/webaudio/index.ts"),
    ("AudioContextLatencyCategory", "lib/global/webaudio/index.ts"),
    ("AudioContextOptions", "lib/global/webaudio/index.ts"),
    ("AudioContextRenderSizeCategory", "lib/global/webaudio/index.ts"),
    ("AudioContextState", "lib/global/webaudio/index.ts"),
    ("AudioNodeOptions", "lib/global/webaudio/index.ts"),
    ("AudioProcessingEventInit", "lib/global/webaudio/index.ts"),
    ("AudioSinkOptions", "lib/global/webaudio/index.ts"),
    ("AudioSinkType", "lib/global/webaudio/index.ts"),
    ("AudioTimestamp", "lib/global/webaudio/index.ts"),
    ("AutomationRate", "lib/global/webaudio/index.ts"),
    ("BiquadFilterOptions", "lib/global/webaudio/index.ts"),
    ("BiquadFilterType", "lib/global/webaudio/index.ts"),
    ("ChannelCountMode", "lib/global/webaudio/index.ts"),
    ("ChannelInterpretation", "lib/global/webaudio/index.ts"),
    ("ChannelMergerOptions", "lib/global/webaudio/index.ts"),
    ("ChannelSplitterOptions", "lib/global/webaudio/index.ts"),
    ("ConstantSourceOptions", "lib/global/webaudio/index.ts"),
    ("ConvolverOptions", "lib/global/webaudio/index.ts"),
    ("DelayOptions", "lib/global/webaudio/index.ts"),
    ("DistanceModelType", "lib/global/webaudio/index.ts"),
    ("DynamicsCompressorOptions", "lib/global/webaudio/index.ts"),
    ("GainOptions", "lib/global/webaudio/index.ts"),
    ("HTMLMediaElement", "lib/global/webaudio/index.ts"),
    ("IIRFilterOptions", "lib/global/webaudio/index.ts"),
    ("MediaElementAudioSourceOptions", "lib/global/webaudio/index.ts"),
    ("MediaStreamAudioSourceOptions", "lib/global/webaudio/index.ts"),
    ("MediaStreamTrackAudioSourceOptions", "lib/global/webaudio/index.ts"),
    ("OfflineAudioCompletionEventInit", "lib/global/webaudio/index.ts"),
    ("OfflineAudioContextOptions", "lib/global/webaudio/index.ts"),
    ("OscillatorOptions", "lib/global/webaudio/index.ts"),
    ("OscillatorType", "lib/global/webaudio/index.ts"),
    ("OverSampleType", "lib/global/webaudio/index.ts"),
    ("PannerOptions", "lib/global/webaudio/index.ts"),
    ("PanningModelType", "lib/global/webaudio/index.ts"),
    ("PeriodicWaveConstraints", "lib/global/webaudio/index.ts"),
    ("PeriodicWaveOptions", "lib/global/webaudio/index.ts"),
    ("StereoPannerOptions", "lib/global/webaudio/index.ts"),
    ("WaveShaperOptions", "lib/global/webaudio/index.ts"),
    ("WorkletOptions", "lib/global/webaudio/index.ts"),
    // Canvas 2D, which the HTML standard puts on the global object with no
    // module to import it from. `ferrits:canvas` is the same objects under a
    // specifier.
    ("CanvasGradient", "lib/global/canvas/index.ts"),
    ("CanvasPattern", "lib/global/canvas/index.ts"),
    ("CanvasRenderingContext2D", "lib/global/canvas/index.ts"),
    ("ImageBitmap", "lib/global/canvas/index.ts"),
    ("ImageBitmapRenderingContext", "lib/global/canvas/index.ts"),
    ("ImageData", "lib/global/canvas/index.ts"),
    ("OffscreenCanvas", "lib/global/canvas/index.ts"),
    ("OffscreenCanvasRenderingContext2D", "lib/global/canvas/index.ts"),
    ("Path2D", "lib/global/canvas/index.ts"),
    ("TextMetrics", "lib/global/canvas/index.ts"),
    ("createImageBitmap", "lib/global/canvas/index.ts"),
    ("CanvasColorType", "lib/global/canvas/index.ts"),
    ("CanvasCompositing", "lib/global/canvas/index.ts"),
    ("CanvasDirection", "lib/global/canvas/index.ts"),
    ("CanvasDrawImage", "lib/global/canvas/index.ts"),
    ("CanvasDrawPath", "lib/global/canvas/index.ts"),
    ("CanvasFillRule", "lib/global/canvas/index.ts"),
    ("CanvasFillStrokeStyles", "lib/global/canvas/index.ts"),
    ("CanvasFilters", "lib/global/canvas/index.ts"),
    ("CanvasFontKerning", "lib/global/canvas/index.ts"),
    ("CanvasFontStretch", "lib/global/canvas/index.ts"),
    ("CanvasFontVariantCaps", "lib/global/canvas/index.ts"),
    ("CanvasImageData", "lib/global/canvas/index.ts"),
    ("CanvasImageSmoothing", "lib/global/canvas/index.ts"),
    ("CanvasImageSource", "lib/global/canvas/index.ts"),
    ("CanvasLineCap", "lib/global/canvas/index.ts"),
    ("CanvasLineJoin", "lib/global/canvas/index.ts"),
    ("CanvasPath", "lib/global/canvas/index.ts"),
    ("CanvasPathDrawingStyles", "lib/global/canvas/index.ts"),
    ("CanvasRect", "lib/global/canvas/index.ts"),
    ("CanvasRenderingContext2DSettings", "lib/global/canvas/index.ts"),
    ("CanvasShadowStyles", "lib/global/canvas/index.ts"),
    ("CanvasState", "lib/global/canvas/index.ts"),
    ("CanvasText", "lib/global/canvas/index.ts"),
    ("CanvasTextAlign", "lib/global/canvas/index.ts"),
    ("CanvasTextBaseline", "lib/global/canvas/index.ts"),
    ("CanvasTextDrawingStyles", "lib/global/canvas/index.ts"),
    ("CanvasTextRendering", "lib/global/canvas/index.ts"),
    ("CanvasTransform", "lib/global/canvas/index.ts"),
    ("ColorSpaceConversion", "lib/global/canvas/index.ts"),
    ("GlobalCompositeOperation", "lib/global/canvas/index.ts"),
    ("ImageBitmapOptions", "lib/global/canvas/index.ts"),
    ("ImageBitmapRenderingContextSettings", "lib/global/canvas/index.ts"),
    ("ImageBitmapSource", "lib/global/canvas/index.ts"),
    ("ImageDataPixelFormat", "lib/global/canvas/index.ts"),
    ("ImageDataSettings", "lib/global/canvas/index.ts"),
    ("ImageEncodeOptions", "lib/global/canvas/index.ts"),
    ("ImageOrientation", "lib/global/canvas/index.ts"),
    ("ImageSmoothingQuality", "lib/global/canvas/index.ts"),
    ("OffscreenRenderingContextId", "lib/global/canvas/index.ts"),
    ("PremultiplyAlpha", "lib/global/canvas/index.ts"),
    ("ResizeQuality", "lib/global/canvas/index.ts"),
    // WebGPU, whose every interface and constant namespace the specification
    // puts on the global object and gives no module for. A page has them and
    // so does Deno, which loads them on the first read for the cold start's
    // sake; here the loader adds the file where one of the names is
    // unresolved, so a program that never writes one never links the package.
    // `ferrits:webgpu` is the same objects under a specifier.
    ("GPU", "lib/global/webgpu/index.ts"),
    ("GPUAdapter", "lib/global/webgpu/index.ts"),
    ("GPUAdapterInfo", "lib/global/webgpu/index.ts"),
    ("GPUBindGroup", "lib/global/webgpu/index.ts"),
    ("GPUBindGroupLayout", "lib/global/webgpu/index.ts"),
    ("GPUBuffer", "lib/global/webgpu/index.ts"),
    ("GPUBufferUsage", "lib/global/webgpu/index.ts"),
    ("GPUCanvasContext", "lib/global/webgpu/index.ts"),
    ("GPUColorWrite", "lib/global/webgpu/index.ts"),
    ("GPUCommandBuffer", "lib/global/webgpu/index.ts"),
    ("GPUCommandEncoder", "lib/global/webgpu/index.ts"),
    ("GPUCompilationInfo", "lib/global/webgpu/index.ts"),
    ("GPUCompilationMessage", "lib/global/webgpu/index.ts"),
    ("GPUComputePassEncoder", "lib/global/webgpu/index.ts"),
    ("GPUComputePipeline", "lib/global/webgpu/index.ts"),
    ("GPUDevice", "lib/global/webgpu/index.ts"),
    ("GPUDeviceLostInfo", "lib/global/webgpu/index.ts"),
    ("GPUError", "lib/global/webgpu/index.ts"),
    ("GPUExternalTexture", "lib/global/webgpu/index.ts"),
    ("GPUInternalError", "lib/global/webgpu/index.ts"),
    ("GPUMapMode", "lib/global/webgpu/index.ts"),
    ("GPUOutOfMemoryError", "lib/global/webgpu/index.ts"),
    ("GPUPipelineError", "lib/global/webgpu/index.ts"),
    ("GPUPipelineLayout", "lib/global/webgpu/index.ts"),
    ("GPUQuerySet", "lib/global/webgpu/index.ts"),
    ("GPUQueue", "lib/global/webgpu/index.ts"),
    ("GPURenderBundle", "lib/global/webgpu/index.ts"),
    ("GPURenderBundleEncoder", "lib/global/webgpu/index.ts"),
    ("GPURenderPassEncoder", "lib/global/webgpu/index.ts"),
    ("GPURenderPipeline", "lib/global/webgpu/index.ts"),
    ("GPUSampler", "lib/global/webgpu/index.ts"),
    ("GPUShaderModule", "lib/global/webgpu/index.ts"),
    ("GPUShaderStage", "lib/global/webgpu/index.ts"),
    ("GPUSupportedFeatures", "lib/global/webgpu/index.ts"),
    ("GPUSupportedLimits", "lib/global/webgpu/index.ts"),
    ("GPUTexture", "lib/global/webgpu/index.ts"),
    ("GPUTextureUsage", "lib/global/webgpu/index.ts"),
    ("GPUTextureView", "lib/global/webgpu/index.ts"),
    ("GPUUncapturedErrorEvent", "lib/global/webgpu/index.ts"),
    ("GPUValidationError", "lib/global/webgpu/index.ts"),
    ("WGSLLanguageFeatures", "lib/global/webgpu/index.ts"),
    // Node's `navigator`, with WebGPU's entry point and the Gamepad API on
    // it, and the gamepad classes a page has as globals.
    ("navigator", "lib/global/navigator/index.ts"),
    ("Navigator", "lib/global/navigator/index.ts"),
    ("Gamepad", "lib/global/navigator/index.ts"),
    ("GamepadButton", "lib/global/navigator/index.ts"),
    ("GamepadEvent", "lib/global/navigator/index.ts"),
    ("GamepadHapticActuator", "lib/global/navigator/index.ts"),
    // The Geometry Interfaces, which a page has as globals and which the 2D
    // context's `getTransform` answers one of. `ferrits:geometry` is the same
    // classes under a specifier.
    ("DOMMatrix", "lib/global/geometry/index.ts"),
    ("DOMMatrixReadOnly", "lib/global/geometry/index.ts"),
    ("DOMPoint", "lib/global/geometry/index.ts"),
    ("DOMPointReadOnly", "lib/global/geometry/index.ts"),
    ("DOMQuad", "lib/global/geometry/index.ts"),
    ("DOMRect", "lib/global/geometry/index.ts"),
    ("DOMRectList", "lib/global/geometry/index.ts"),
    ("DOMRectReadOnly", "lib/global/geometry/index.ts"),
    ("DOMMatrix2DInit", "lib/global/geometry/index.ts"),
    ("DOMMatrixInit", "lib/global/geometry/index.ts"),
    ("DOMPointInit", "lib/global/geometry/index.ts"),
    ("DOMQuadInit", "lib/global/geometry/index.ts"),
    ("DOMRectInit", "lib/global/geometry/index.ts"),
];

/// The prefix this project's own packages are spelled under.
pub const PACKAGE_SCOPE: &str = "@ferrits/";

/// Where the embedded packages are, which the resolver searches after the
/// project's own `node_modules`.
pub fn embedded_root() -> std::path::PathBuf {
    crate::runtime_dir().join("lib")
}

/// The file behind a node module, where a file is what implements it.
pub fn node_source(spec: &str) -> Option<&'static str> {
    NODE_SOURCES.iter().find(|(s, _)| *s == spec).map(|(_, f)| *f)
}

/// The names an `AudioWorkletGlobalScope` has that a page's global object
/// does not, for a file an `addModule` reached.
///
/// A realm of its own because two of them are names the page has too:
/// `AudioWorkletNodeOptions` is what a node is made with on one side and what
/// its processor is handed on the other. A worklet file looks here first and
/// in `GLOBAL_SOURCES` after, so `Temporal` is still there, and a page never
/// looks here, so `sampleRate` is not a global of one.
pub static WORKLET_SOURCES: &[(&str, &str)] = &[
    ("AudioParamDescriptor", "lib/global/audioworklet/index.ts"),
    ("AudioWorkletNodeOptions", "lib/global/audioworklet/index.ts"),
    ("AudioWorkletProcessor", "lib/global/audioworklet/index.ts"),
    ("AudioWorkletProcessorConstructor", "lib/global/audioworklet/index.ts"),
    ("AudioWorkletProcessorImpl", "lib/global/audioworklet/index.ts"),
    ("AutomationRate", "lib/global/audioworklet/index.ts"),
    ("currentFrame", "lib/global/audioworklet/index.ts"),
    ("currentTime", "lib/global/audioworklet/index.ts"),
    ("port", "lib/global/audioworklet/index.ts"),
    ("registerProcessor", "lib/global/audioworklet/index.ts"),
    ("renderQuantumSize", "lib/global/audioworklet/index.ts"),
    ("sampleRate", "lib/global/audioworklet/index.ts"),
];

/// The file behind a global in a page's realm, where the name is one.
pub fn global_source(name: &str) -> Option<&'static str> {
    GLOBAL_SOURCES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

/// The file behind a global in the realm a file is in.
pub fn global_source_in(name: &str, worklet: bool) -> Option<&'static str> {
    let own = worklet.then(|| WORKLET_SOURCES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)).flatten();
    own.or_else(|| global_source(name))
}

/// The name as the tables spell it, where it is a global of either realm.
pub fn global_name(name: &str) -> Option<&'static str> {
    GLOBAL_SOURCES.iter().chain(WORKLET_SOURCES).find(|(n, _)| *n == name).map(|(n, _)| *n)
}

/// The package a specifier in this project's namespace names:
/// `ferrits:tui/widgets` is `@ferrits/tui/widgets`.
pub fn package_specifier(spec: &str) -> Option<String> {
    let rest = spec.strip_prefix(crate::api::FERRITS_NS)?;
    if rest.is_empty() {
        return None;
    }
    Some(format!("{PACKAGE_SCOPE}{rest}"))
}

/// The specifier a file under the unpacked tree answers to, for a message.
///
/// Nothing can be done with a path into a cache directory, and it is a
/// different path on every machine. `rel` is `lib/@ferrits/tui/widgets.ts`
/// or `lib/node/test/index.ts`.
pub fn display_name(rel: &str) -> Option<String> {
    if let Some((spec, _)) = NODE_SOURCES.iter().find(|(_, f)| *f == rel) {
        return Some((*spec).to_string());
    }
    if WORKLET_SOURCES.iter().any(|(_, f)| *f == rel) {
        return Some("the `AudioWorkletGlobalScope`".to_string());
    }
    if let Some((name, _)) = GLOBAL_SOURCES.iter().find(|(_, f)| *f == rel) {
        return Some(format!("the `{name}` global"));
    }
    for (package, exports) in embedded_packages() {
        for (sub, file) in exports {
            if format!("lib/{package}/{}", file.strip_prefix("./").unwrap_or(file)) == rel {
                let name = package.strip_prefix(PACKAGE_SCOPE).unwrap_or(package);
                return Some(if sub == "." {
                    format!("{}{name}", crate::api::FERRITS_NS)
                } else {
                    format!("{}{name}/{}", crate::api::FERRITS_NS, &sub[2..])
                });
            }
        }
    }
    None
}

/// Every specifier the embedded packages export, spelled in this project's
/// namespace, for the error that follows a name none of them answers.
pub fn package_specifiers() -> Vec<String> {
    let mut out = Vec::new();
    for (package, exports) in embedded_packages() {
        let name = package.strip_prefix(PACKAGE_SCOPE).unwrap_or(package);
        for (sub, _) in exports {
            out.push(if sub == "." {
                format!("{}{name}", crate::api::FERRITS_NS)
            } else {
                format!("{}{name}/{}", crate::api::FERRITS_NS, &sub[2..])
            });
        }
    }
    out.dedup();
    out
}

/// A package's name and its exports, each a subpath and the file it names.
type Package = (String, Vec<(String, String)>);

/// The embedded packages and what each exports, read once from the
/// unpacked tree. For names in messages only; resolution is the resolver's.
fn embedded_packages() -> &'static [Package] {
    static ALL: OnceLock<Vec<Package>> = OnceLock::new();
    ALL.get_or_init(|| {
        let scope = embedded_root().join(PACKAGE_SCOPE.trim_end_matches('/'));
        let Ok(entries) = std::fs::read_dir(&scope) else { return Vec::new() };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().join("package.json").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|n| {
                let exports = read_exports(&scope.join(&n));
                (format!("{PACKAGE_SCOPE}{n}"), exports)
            })
            .collect()
    })
}

fn export_files(value: &serde_json::Value, files: &mut Vec<String>) -> bool {
    match value {
        serde_json::Value::String(file) => files.push(file.clone()),
        serde_json::Value::Object(conditions) => {
            for target in conditions.values() {
                if !export_files(target, files) { return false; }
            }
        }
        serde_json::Value::Array(targets) => {
            for target in targets {
                if !export_files(target, files) { return false; }
            }
        }
        serde_json::Value::Null => {}
        _ => return false,
    }
    true
}

// Diagnostics name any file a condition can select; resolution still belongs
// to the resolver, including condition order and fallback selection.
pub fn read_exports(dir: &Path) -> Vec<(String, String)> {
    let path = dir.join("package.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => crate::fail(&format!("reading {}: {e}", path.display())),
    };
    let doc: serde_json::Value = match serde_json::from_str(&text) {
        Ok(d) => d,
        Err(e) => crate::fail(&format!("{}: {e}", path.display())),
    };
    let Some(exports) = doc.get("exports") else {
        crate::fail(&format!("{}: a package here needs an `exports` naming its entry points", path.display()));
    };
    let entries = match exports {
        serde_json::Value::Object(map) if map.keys().any(|key| key.starts_with('.')) =>
            map.iter().map(|(key, value)| (key.as_str(), value)).collect(),
        value => vec![(".", value)],
    };
    let mut out = Vec::new();
    for (subpath, value) in entries {
        let mut files = Vec::new();
        if !export_files(value, &mut files) {
            crate::fail(&format!("{}: export `{subpath}` has an invalid target", path.display()));
        }
        out.extend(files.into_iter().map(|file| (subpath.to_string(), file)));
    }
    out
}

/// A package under this module's own name, for the error a program written
/// against the wrong half of a namespace gets.
///
/// `ferrits:tui` is the terminal
/// and `ferrits:tui/widgets` is the widget layer, and every class is in the
/// second.
pub fn library_under(module: &str) -> Option<String> {
    let prefix = format!("{module}/");
    package_specifiers().into_iter().find(|n| n.starts_with(&prefix))
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostic_exports_include_conditional_and_fallback_files() {
        let value = serde_json::json!({
            "ferrits": "./index.ts",
            "import": { "node": "./node.js", "default": "./browser.js" },
            "default": [null, "./fallback.js"],
            "types": "./index.d.ts"
        });
        let mut files = Vec::new();
        assert!(super::export_files(&value, &mut files));
        files.sort();
        assert_eq!(files, ["./browser.js", "./fallback.js", "./index.d.ts", "./index.ts", "./node.js"]);
        assert!(!super::export_files(&serde_json::json!(42), &mut Vec::new()));
    }
}
