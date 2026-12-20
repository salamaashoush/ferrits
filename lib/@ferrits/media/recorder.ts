// W3C MediaStream Recording (`MediaRecorder`, `BlobEvent`) built directly over
// ferrits's WebCodecs `AudioEncoder` (Opus) + `VideoEncoder` (VP8/VP9/AV1) and
// the streaming WebM/EBML muxer in `./webm.ts`.

import {
  AudioData,
  AudioEncoder,
  VideoEncoder,
  type EncodedAudioChunk,
  type EncodedVideoChunk,
  type VideoFrame,
} from "ferrits:webcodecs";
import {
  MediaStream,
  type AudioTrackSink,
  type MediaStreamTrack,
  type VideoTrackSink,
} from "./stream.ts";
import { WebmMuxer, type WebmAudioTrack, type WebmVideoTrack } from "./webm.ts";

export type RecordingState = "inactive" | "recording" | "paused";

export interface MediaRecorderOptions {
  mimeType?: string;
  audioBitsPerSecond?: number;
  videoBitsPerSecond?: number;
  bitsPerSecond?: number;
}

export interface BlobEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  data: Blob;
  timecode?: number;
}

export class BlobEvent extends Event {
  readonly data: Blob;
  readonly timecode: number;

  constructor(type: string, init: BlobEventInit) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.data = init.data;
    this.timecode = init.timecode ?? performance.now();
  }
}

interface ParsedMime {
  mimeType: string;
  videoCodec: "vp8" | "vp09.00.10.08" | "av01.0.04M.08" | null;
  videoMuxId: "V_VP8" | "V_VP9" | "V_AV1" | null;
  audioCodec: "opus" | null;
}

function parseMimeType(mime: string): ParsedMime | null {
  const trimmed = mime.trim().toLowerCase();
  if (trimmed === "" || trimmed === "video/webm" || trimmed === "audio/webm") {
    const isAudioOnly = trimmed === "audio/webm";
    return {
      mimeType: isAudioOnly ? "audio/webm;codecs=opus" : "video/webm;codecs=vp8,opus",
      videoCodec: isAudioOnly ? null : "vp8",
      videoMuxId: isAudioOnly ? null : "V_VP8",
      audioCodec: "opus",
    };
  }
  const base = trimmed.split(";")[0]!.trim();
  if (base !== "video/webm" && base !== "audio/webm") return null;
  const codecsMatch = trimmed.match(/codecs\s*=\s*"?([^";]+)"?/);
  if (codecsMatch === null) {
    const isAudio = base === "audio/webm";
    return {
      mimeType: mime,
      videoCodec: isAudio ? null : "vp8",
      videoMuxId: isAudio ? null : "V_VP8",
      audioCodec: "opus",
    };
  }
  const parts = codecsMatch[1]!.split(",").map((s) => s.trim()).filter((s) => s.length > 0);
  let videoCodec: "vp8" | "vp09.00.10.08" | "av01.0.04M.08" | null = null;
  let videoMuxId: "V_VP8" | "V_VP9" | "V_AV1" | null = null;
  let audioCodec: "opus" | null = null;
  for (let i = 0; i < parts.length; i++) {
    const c = parts[i]!;
    if (c === "vp8") {
      videoCodec = "vp8";
      videoMuxId = "V_VP8";
    } else if (c === "vp9" || c.startsWith("vp09.")) {
      videoCodec = "vp09.00.10.08";
      videoMuxId = "V_VP9";
    } else if (c === "av1" || c.startsWith("av01.")) {
      videoCodec = "av01.0.04M.08";
      videoMuxId = "V_AV1";
    } else if (c === "opus") {
      audioCodec = "opus";
    } else {
      return null;
    }
  }
  if (base === "audio/webm" && videoCodec !== null) return null;
  return { mimeType: mime, videoCodec, videoMuxId, audioCodec };
}

export class MediaRecorder extends EventTarget {
  readonly stream: MediaStream;
  private _mimeType: string;
  private _state: RecordingState = "inactive";
  readonly videoBitsPerSecond: number;
  readonly audioBitsPerSecond: number;

  ondataavailable: ((ev: BlobEvent) => void) | null = null;
  onstart: ((ev: Event) => void) | null = null;
  onstop: ((ev: Event) => void) | null = null;
  onpause: ((ev: Event) => void) | null = null;
  onresume: ((ev: Event) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;

  private _parsed: ParsedMime;
  private _muxer: WebmMuxer | null = null;
  private _audioEncoder: AudioEncoder | null = null;
  private _videoEncoder: VideoEncoder | null = null;
  private _audioTrack: MediaStreamTrack | null = null;
  private _videoTrack: MediaStreamTrack | null = null;
  private _audioSink: AudioTrackSink | null = null;
  private _videoSink: VideoTrackSink | null = null;
  private _timesliceTimer: ReturnType<typeof setInterval> | null = null;
  private _videoConfigured = false;
  private _audioConfigured = false;
  private _videoFrameCount = 0;
  private _pauseStartedUs = -1;
  private _pausedOffsetUs = 0;

  static isTypeSupported(mimeType: string): boolean {
    return parseMimeType(mimeType) !== null;
  }

  constructor(stream: MediaStream, options: MediaRecorderOptions = {}) {
    super();
    const requested = options.mimeType ?? "";
    const parsed = parseMimeType(requested);
    if (parsed === null) {
      throw new DOMException(`Unsupported MediaRecorder mimeType '${requested}'`, "NotSupportedError");
    }
    this.stream = stream;
    this._parsed = parsed;
    this._mimeType = requested !== "" ? requested : parsed.mimeType;
    const totalBps = options.bitsPerSecond;
    this.audioBitsPerSecond = options.audioBitsPerSecond ?? (totalBps !== undefined ? Math.min(128_000, Math.floor(totalBps / 4)) : 128_000);
    this.videoBitsPerSecond = options.videoBitsPerSecond ?? (totalBps !== undefined ? Math.max(250_000, totalBps - this.audioBitsPerSecond) : 2_500_000);
  }

  get mimeType(): string { return this._mimeType; }
  get state(): RecordingState { return this._state; }

  start(timeslice?: number): void {
    if (this._state !== "inactive") {
      throw new DOMException("Failed to execute 'start' on 'MediaRecorder': The MediaRecorder's state is not 'inactive'.", "InvalidStateError");
    }
    const videoTracks = this.stream.getVideoTracks();
    const audioTracks = this.stream.getAudioTracks();
    this._videoTrack = videoTracks.length > 0 ? videoTracks[0]! : null;
    this._audioTrack = audioTracks.length > 0 ? audioTracks[0]! : null;
    if (this._videoTrack === null && this._audioTrack === null) {
      throw new DOMException("MediaStream has no audio or video tracks", "NotSupportedError");
    }

    const videoTrackSpec: WebmVideoTrack | null =
      this._videoTrack !== null && this._parsed.videoMuxId !== null
        ? {
            codecId: this._parsed.videoMuxId,
            width: this._videoTrack.getSettings().width ?? 640,
            height: this._videoTrack.getSettings().height ?? 480,
          }
        : null;
    const audioTrackSpec: WebmAudioTrack | null =
      this._audioTrack !== null
        ? {
            codecId: "A_OPUS",
            sampleRate: this._audioTrack.getSettings().sampleRate ?? 48000,
            channels: Math.min(2, Math.max(1, this._audioTrack.getSettings().channelCount ?? 1)),
          }
        : null;

    this._muxer = new WebmMuxer(videoTrackSpec, audioTrackSpec);
    this._videoConfigured = false;
    this._audioConfigured = false;
    this._videoFrameCount = 0;
    this._pauseStartedUs = -1;
    this._pausedOffsetUs = 0;

    const isOpusRate = (r: number): boolean =>
      r === 8000 || r === 12000 || r === 16000 || r === 24000 || r === 48000;

    if (audioTrackSpec !== null && this._audioTrack !== null) {
      const encoder = new AudioEncoder({
        output: (chunk: EncodedAudioChunk) => {
          const bytes = new Uint8Array(chunk.byteLength);
          chunk.copyTo(bytes);
          this._muxer?.addAudioChunk(bytes, chunk.timestamp, chunk.type === "key");
        },
        error: () => {
          this._emitSimple("error");
        },
      });
      this._audioEncoder = encoder;
      const sink: AudioTrackSink = (channels, sampleRate, timestampUs) => {
        if (this._state !== "recording") return;
        const chCount = Math.min(2, Math.max(1, channels.length));
        const inFrames = channels[0]!.length;
        if (inFrames <= 0) return;
        const targetRate = isOpusRate(sampleRate) ? sampleRate : 48000;
        const outFrames = targetRate === sampleRate
          ? inFrames
          : Math.max(1, Math.round((inFrames * targetRate) / sampleRate));
        if (!this._audioConfigured) {
          this._audioConfigured = true;
          encoder.configure({
            codec: "opus",
            sampleRate: targetRate,
            numberOfChannels: chCount,
            bitrate: this.audioBitsPerSecond,
          });
        }
        const planar = new Float32Array(outFrames * chCount);
        if (targetRate === sampleRate) {
          for (let c = 0; c < chCount; c++) {
            planar.set(channels[c]!, c * outFrames);
          }
        } else {
          const ratio = (inFrames - 1) / Math.max(1, outFrames - 1);
          for (let c = 0; c < chCount; c++) {
            const src = channels[c]!;
            const base = c * outFrames;
            for (let i = 0; i < outFrames; i++) {
              const pos = i * ratio;
              const lo = Math.floor(pos);
              const hi = Math.min(inFrames - 1, lo + 1);
              const frac = pos - lo;
              planar[base + i] = src[lo]! * (1 - frac) + src[hi]! * frac;
            }
          }
        }
        const adjustedTs = Math.max(0, timestampUs - this._pausedOffsetUs);
        const data = new AudioData({
          format: "f32-planar",
          sampleRate: targetRate,
          numberOfFrames: outFrames,
          numberOfChannels: chCount,
          timestamp: adjustedTs,
          data: planar,
        });
        encoder.encode(data);
        data.close();
      };
      this._audioSink = sink;
      this._audioTrack._addAudioSink(sink);
    }

    if (videoTrackSpec !== null && this._videoTrack !== null && this._parsed.videoCodec !== null) {
      const vCodec = this._parsed.videoCodec;
      const encoder = new VideoEncoder({
        output: (chunk: EncodedVideoChunk) => {
          const bytes = new Uint8Array(chunk.byteLength);
          chunk.copyTo(bytes);
          this._muxer?.addVideoChunk(bytes, chunk.timestamp, chunk.type === "key");
        },
        error: () => {
          this._emitSimple("error");
        },
      });
      this._videoEncoder = encoder;
      const sink: VideoTrackSink = (frame: VideoFrame) => {
        if (this._state !== "recording") {
          frame.close();
          return;
        }
        if (!this._videoConfigured) {
          this._videoConfigured = true;
          encoder.configure({
            codec: vCodec,
            width: frame.codedWidth,
            height: frame.codedHeight,
            bitrate: this.videoBitsPerSecond,
            framerate: this._videoTrack?.getSettings().frameRate ?? 30,
          });
        }
        const keyFrame = (this._videoFrameCount % 60) === 0;
        this._videoFrameCount += 1;
        encoder.encode(frame, { keyFrame });
        frame.close();
      };
      this._videoSink = sink;
      this._videoTrack._addVideoSink(sink);
    }

    this._state = "recording";
    this._emitSimple("start");

    if (timeslice !== undefined && Number.isFinite(timeslice) && timeslice > 0) {
      this._timesliceTimer = setInterval(() => {
        if (this._state === "recording") this._flushBlob(false);
      }, Math.max(10, Math.floor(timeslice)));
    }
  }

  pause(): void {
    if (this._state === "inactive") {
      throw new DOMException("Failed to execute 'pause' on 'MediaRecorder': The MediaRecorder's state is 'inactive'.", "InvalidStateError");
    }
    if (this._state === "paused") return;
    this._state = "paused";
    this._pauseStartedUs = Math.round(performance.now() * 1000);
    this._emitSimple("pause");
  }

  resume(): void {
    if (this._state === "inactive") {
      throw new DOMException("Failed to execute 'resume' on 'MediaRecorder': The MediaRecorder's state is 'inactive'.", "InvalidStateError");
    }
    if (this._state === "recording") return;
    if (this._pauseStartedUs >= 0) {
      this._pausedOffsetUs += Math.max(0, Math.round(performance.now() * 1000) - this._pauseStartedUs);
      this._pauseStartedUs = -1;
    }
    this._state = "recording";
    this._emitSimple("resume");
  }

  requestData(): void {
    if (this._state === "inactive") {
      throw new DOMException("Failed to execute 'requestData' on 'MediaRecorder': The MediaRecorder's state is 'inactive'.", "InvalidStateError");
    }
    this._flushBlob(true);
  }

  stop(): void {
    if (this._state === "inactive") {
      throw new DOMException("Failed to execute 'stop' on 'MediaRecorder': The MediaRecorder's state is 'inactive'.", "InvalidStateError");
    }
    this._state = "inactive";
    if (this._timesliceTimer !== null) {
      clearInterval(this._timesliceTimer);
      this._timesliceTimer = null;
    }
    if (this._audioTrack !== null && this._audioSink !== null) {
      this._audioTrack._removeAudioSink(this._audioSink);
    }
    if (this._videoTrack !== null && this._videoSink !== null) {
      this._videoTrack._removeVideoSink(this._videoSink);
    }
    this._audioTrack = null;
    this._videoTrack = null;
    this._audioSink = null;
    this._videoSink = null;

    const aEnc = this._audioEncoder;
    const vEnc = this._videoEncoder;
    this._audioEncoder = null;
    this._videoEncoder = null;

    const finish = async (): Promise<void> => {
      try {
        if (aEnc !== null && aEnc.state === "configured") await aEnc.flush();
        if (vEnc !== null && vEnc.state === "configured") await vEnc.flush();
      } catch {
        // ignore flush errors if encoder already closed
      } finally {
        if (aEnc !== null && aEnc.state !== "closed") aEnc.close();
        if (vEnc !== null && vEnc.state !== "closed") vEnc.close();
      }
      this._flushBlob(true);
      this._muxer = null;
      this._emitSimple("stop");
    };
    void finish();
  }

  private _flushBlob(emitEmpty: boolean): void {
    const bytes = this._muxer?.drain() ?? null;
    if (bytes === null && !emitEmpty) return;
    const blob = bytes !== null
      ? new Blob([bytes], { type: this._mimeType })
      : new Blob([new Uint8Array(0)], { type: this._mimeType });
    const ev = new BlobEvent("dataavailable", { data: blob, timecode: performance.now() });
    if (this.ondataavailable !== null) this.ondataavailable(ev);
    this.dispatchEvent(ev);
  }

  private _emitSimple(name: "start" | "stop" | "pause" | "resume" | "error"): void {
    const ev = new Event(name);
    if (name === "start" && this.onstart !== null) this.onstart(ev);
    else if (name === "stop" && this.onstop !== null) this.onstop(ev);
    else if (name === "pause" && this.onpause !== null) this.onpause(ev);
    else if (name === "resume" && this.onresume !== null) this.onresume(ev);
    else if (name === "error" && this.onerror !== null) this.onerror(ev);
    this.dispatchEvent(ev);
  }
}
