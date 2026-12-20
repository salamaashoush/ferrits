// W3C MediaStream Track Insertable Streams (`MediaStreamTrackProcessor`,
// `MediaStreamTrackGenerator`) and Canvas Capture (`CanvasCaptureMediaStreamTrack`,
// `captureCanvasStream`) written in pure TypeScript over `MediaStreamTrack`,
// WebCodecs `VideoFrame`/`AudioData`, and `ferrits:canvas`.

import { VideoFrame, AudioData } from "ferrits:webcodecs";
import { OffscreenCanvas, CanvasSurface } from "ferrits:canvas";
import {
  MediaStream,
  MediaStreamTrack,
  type AudioTrackSink,
  type VideoTrackSink,
} from "./stream.ts";

export interface MediaStreamTrackProcessorInit {
  track: MediaStreamTrack;
  maxBufferSize?: number;
}

export type MediaStreamFrame = VideoFrame | AudioData;

/// Exposes a `MediaStreamTrack`'s live `VideoFrame` or `AudioData` stream as a
/// standard `ReadableStream` for WebGPU processing, WebCodecs encoding, or DSP.
export class MediaStreamTrackProcessor {
  readonly readable: ReadableStream<MediaStreamFrame>;

  constructor(init: MediaStreamTrackProcessorInit) {
    const track = init.track;
    const maxBuffer = Math.max(1, Math.trunc(init.maxBufferSize ?? 4));
    let videoSink: VideoTrackSink | null = null;
    let audioSink: AudioTrackSink | null = null;
    let endedHandler: (() => void) | null = null;
    const queue: MediaStreamFrame[] = [];
    let closed = false;

    const detach = (): void => {
      if (videoSink !== null) {
        track._removeVideoSink(videoSink);
        videoSink = null;
      }
      if (audioSink !== null) {
        track._removeAudioSink(audioSink);
        audioSink = null;
      }
      if (endedHandler !== null) {
        track.removeEventListener("ended", endedHandler);
        endedHandler = null;
      }
    };

    const drainQueue = (): void => {
      for (let i = 0; i < queue.length; i++) {
        queue[i]!.close();
      }
      queue.length = 0;
    };

    this.readable = new ReadableStream<MediaStreamFrame>({
      start(controller) {
        if (track.readyState === "ended") {
          closed = true;
          controller.close();
          return;
        }
        const pushFrame = (frame: MediaStreamFrame): void => {
          if (closed) {
            frame.close();
            return;
          }
          if (controller.desiredSize !== null && controller.desiredSize > 0 && queue.length === 0) {
            controller.enqueue(frame);
            return;
          }
          while (queue.length >= maxBuffer) {
            const dropped = queue.shift();
            if (dropped !== undefined) dropped.close();
          }
          queue.push(frame);
        };

        if (track.kind === "video") {
          videoSink = (frame: VideoFrame) => pushFrame(frame);
          track._addVideoSink(videoSink);
        } else {
          audioSink = (channels: Float32Array[], sampleRate: number, timestampUs: number) => {
            if (channels.length === 0) return;
            const frames = channels[0]!.length;
            if (frames === 0) return;
            const planar = new Float32Array(channels.length * frames);
            for (let ch = 0; ch < channels.length; ch++) {
              planar.set(channels[ch]!, ch * frames);
            }
            const ad = new AudioData({
              format: "f32-planar",
              sampleRate,
              numberOfFrames: frames,
              numberOfChannels: channels.length,
              timestamp: timestampUs,
              data: planar,
            });
            pushFrame(ad);
          };
          track._addAudioSink(audioSink);
        }

        endedHandler = () => {
          if (closed) return;
          closed = true;
          detach();
          while (queue.length > 0) {
            controller.enqueue(queue.shift()!);
          }
          controller.close();
        };
        track.addEventListener("ended", endedHandler);
      },
      pull(controller) {
        if (queue.length > 0) {
          controller.enqueue(queue.shift()!);
        }
      },
      cancel() {
        closed = true;
        detach();
        drainQueue();
      },
    });
  }
}

export interface MediaStreamTrackGeneratorInit {
  kind: "audio" | "video";
}

/// A `MediaStreamTrack` backed by a standard `WritableStream<VideoFrame | AudioData>`
/// so procedural WebGPU renders, Canvas frames, or DSP buffers can feed directly
/// into `MediaRecorder` or Web Audio `MediaStreamAudioSourceNode`.
export class MediaStreamTrackGenerator extends MediaStreamTrack {
  readonly writable: WritableStream<MediaStreamFrame>;

  constructor(init: MediaStreamTrackGeneratorInit) {
    if (init.kind !== "audio" && init.kind !== "video") {
      throw new TypeError(`Invalid MediaStreamTrackGenerator kind '${String(init.kind)}'`);
    }
    super(init.kind, `generator-${init.kind}`, {});
    this.writable = new WritableStream<MediaStreamFrame>({
      write: (chunk: MediaStreamFrame) => {
        if (this.readyState !== "live") {
          chunk.close();
          throw new DOMException("Cannot write to an ended MediaStreamTrackGenerator", "InvalidStateError");
        }
        if (this.kind === "video") {
          if (!(chunk instanceof VideoFrame)) {
            chunk.close();
            throw new TypeError("Video MediaStreamTrackGenerator expects VideoFrame chunks");
          }
          this._pushVideo(chunk);
          return;
        }
        if (!(chunk instanceof AudioData)) {
          chunk.close();
          throw new TypeError("Audio MediaStreamTrackGenerator expects AudioData chunks");
        }
        const chCount = chunk.numberOfChannels;
        const frames = chunk.numberOfFrames;
        const channels: Float32Array[] = [];
        for (let c = 0; c < chCount; c++) {
          const plane = new Float32Array(frames);
          chunk.copyTo(plane, { planeIndex: c, format: "f32-planar" });
          channels.push(plane);
        }
        const rate = chunk.sampleRate;
        const ts = chunk.timestamp;
        chunk.close();
        this._pushAudio(channels, rate, ts);
      },
      close: () => {
        this.stop();
      },
      abort: () => {
        this.stop();
      },
    });
  }
}

export type CapturableCanvas = OffscreenCanvas | CanvasSurface;

/// A video `MediaStreamTrack` capturing frames from an `OffscreenCanvas` or
/// `CanvasSurface`, with `requestFrame()` for manual/on-demand capture.
export class CanvasCaptureMediaStreamTrack extends MediaStreamTrack {
  readonly canvas: CapturableCanvas;
  private readonly _captureFn: () => void;

  constructor(canvas: CapturableCanvas, frameRate: number, captureFn: () => void, onStop: () => void) {
    super(
      "video",
      "canvas-capture",
      { width: canvas.width, height: canvas.height, frameRate },
      {},
      onStop,
    );
    this.canvas = canvas;
    this._captureFn = captureFn;
  }

  requestFrame(): void {
    if (this.readyState !== "live") return;
    this._captureFn();
  }
}

/// Captures an `OffscreenCanvas` or `CanvasSurface` into a live `MediaStream`
/// suitable for `MediaRecorder` or `MediaStreamTrackProcessor`.
///
/// - `frameRequestRate === 0`: manual mode; call `track.requestFrame()` to emit frames.
/// - `frameRequestRate > 0`: captures on every `CanvasSurface.present()` (throttled
///   to `frameRequestRate` Hz) or on a timer for `OffscreenCanvas`.
/// - `frameRequestRate === undefined`: captures every presented frame (or 30 fps for `OffscreenCanvas`).
export function captureCanvasStream(
  canvas: CapturableCanvas,
  frameRequestRate?: number,
): MediaStream {
  if (frameRequestRate !== undefined && (!Number.isFinite(frameRequestRate) || frameRequestRate < 0)) {
    throw new DOMException("frameRequestRate must be a non-negative finite number", "NotSupportedError");
  }
  const manual = frameRequestRate === 0;
  const targetFps = frameRequestRate ?? 30;
  const minIntervalMs = frameRequestRate !== undefined && frameRequestRate > 0 ? 1000 / frameRequestRate : 0;
  const startedMs = performance.now();
  let lastCaptureMs = -1e9;
  let timer: ReturnType<typeof setInterval> | null = null;
  let presentListener: ((s: CanvasSurface) => void) | null = null;

  let track!: CanvasCaptureMediaStreamTrack;
  const captureNow = (): void => {
    if (track.readyState !== "live") return;
    const nowMs = performance.now();
    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;
    const tsUs = Math.round((nowMs - startedMs) * 1000);
    if (canvas instanceof OffscreenCanvas) {
      const frame = new VideoFrame(canvas, { timestamp: tsUs });
      track._pushVideo(frame);
      return;
    }
    const ctx2d = canvas._context2d();
    if (ctx2d === null) return;
    const img = ctx2d.getImageData(0, 0, w, h, { colorSpace: "srgb", pixelFormat: "rgba-unorm8" });
    const bytes = img.data instanceof Uint8ClampedArray
      ? new Uint8Array(img.data.buffer, img.data.byteOffset, img.data.byteLength)
      : new Uint8Array(w * h * 4);
    const frame = new VideoFrame(bytes, {
      format: "RGBA",
      codedWidth: w,
      codedHeight: h,
      timestamp: tsUs,
    });
    track._pushVideo(frame);
  };

  const onStop = (): void => {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
    if (presentListener !== null && canvas instanceof CanvasSurface) {
      canvas._removePresentListener(presentListener);
      presentListener = null;
    }
  };

  track = new CanvasCaptureMediaStreamTrack(canvas, manual ? 0 : targetFps, captureNow, onStop);

  if (!manual) {
    if (canvas instanceof CanvasSurface) {
      presentListener = () => {
        const now = performance.now();
        if (minIntervalMs <= 0 || now - lastCaptureMs >= minIntervalMs) {
          lastCaptureMs = now;
          captureNow();
        }
      };
      canvas._addPresentListener(presentListener);
    } else {
      const intervalMs = Math.max(1, Math.round(1000 / Math.max(1, targetFps)));
      timer = setInterval(() => captureNow(), intervalMs);
    }
  }

  return new MediaStream([track]);
}
