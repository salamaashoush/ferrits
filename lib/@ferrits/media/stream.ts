// Media Capture and Streams (`MediaStream`, `MediaStreamTrack`, `MediaDevices`,
// `MediaDeviceInfo`) over SDL3 audio/camera capture primitives and synthetic
// push-fed sources (such as Web Audio `MediaStreamAudioDestinationNode`).

import * as raw from "ferrits:audio/raw";
import { VideoFrame } from "ferrits:webcodecs";

export type MediaStreamTrackState = "live" | "ended";
export type MediaDeviceKind = "audioinput" | "audiooutput" | "videoinput";

export interface MediaTrackConstraints {
  deviceId?: string;
  groupId?: string;
  sampleRate?: number;
  channelCount?: number;
  width?: number;
  height?: number;
  frameRate?: number;
  echoCancellation?: boolean;
  noiseSuppression?: boolean;
  autoGainControl?: boolean;
}

export interface MediaStreamConstraints {
  audio?: boolean | MediaTrackConstraints;
  video?: boolean | MediaTrackConstraints;
}

export interface MediaTrackSettings {
  deviceId?: string;
  groupId?: string;
  sampleRate?: number;
  channelCount?: number;
  width?: number;
  height?: number;
  frameRate?: number;
}

export interface MediaTrackCapabilities {
  deviceId?: string;
  groupId?: string;
  sampleRate?: { min: number; max: number };
  channelCount?: { min: number; max: number };
  width?: { min: number; max: number };
  height?: { min: number; max: number };
  frameRate?: { min: number; max: number };
}

export interface MediaTrackSupportedConstraints {
  deviceId: boolean;
  groupId: boolean;
  sampleRate: boolean;
  channelCount: boolean;
  width: boolean;
  height: boolean;
  frameRate: boolean;
  echoCancellation: boolean;
  noiseSuppression: boolean;
  autoGainControl: boolean;
}

export type AudioTrackSink = (channels: Float32Array[], sampleRate: number, timestampUs: number) => void;
export type VideoTrackSink = (frame: VideoFrame) => void;

let idCounter = 1;
function makeId(): string {
  const n = idCounter++;
  const r = Math.floor(Math.random() * 0xffffffff) >>> 0;
  return `ferrits-media-${n}-${r.toString(16)}`;
}

export class MediaStreamTrack extends EventTarget {
  readonly id: string;
  readonly kind: "audio" | "video";
  readonly label: string;
  contentHint = "";
  private _enabled = true;
  private _muted = false;
  private _readyState: MediaStreamTrackState = "live";
  private _constraints: MediaTrackConstraints;
  private _settings: MediaTrackSettings;
  private _onStop: (() => void) | null;
  private _audioSinks: AudioTrackSink[] = [];
  private _videoSinks: VideoTrackSink[] = [];

  onmute: ((ev: Event) => void) | null = null;
  onunmute: ((ev: Event) => void) | null = null;
  onended: ((ev: Event) => void) | null = null;

  constructor(
    kind: "audio" | "video",
    label: string = "",
    settings: MediaTrackSettings = {},
    constraints: MediaTrackConstraints = {},
    onStop: (() => void) | null = null,
  ) {
    super();
    this.id = makeId();
    this.kind = kind;
    this.label = label;
    this._settings = settings;
    this._constraints = constraints;
    this._onStop = onStop;
  }

  get enabled(): boolean { return this._enabled; }
  set enabled(value: boolean) { this._enabled = Boolean(value); }
  get muted(): boolean { return this._muted; }
  get readyState(): MediaStreamTrackState { return this._readyState; }

  getCapabilities(): MediaTrackCapabilities {
    if (this.kind === "audio") {
      return {
        deviceId: this._settings.deviceId,
        groupId: this._settings.groupId,
        sampleRate: { min: 8000, max: 384000 },
        channelCount: { min: 1, max: 8 },
      };
    }
    return {
      deviceId: this._settings.deviceId,
      groupId: this._settings.groupId,
      width: { min: 16, max: 7680 },
      height: { min: 16, max: 4320 },
      frameRate: { min: 1, max: 240 },
    };
  }

  getConstraints(): MediaTrackConstraints {
    return { ...this._constraints };
  }

  getSettings(): MediaTrackSettings {
    return { ...this._settings };
  }

  async applyConstraints(constraints: MediaTrackConstraints = {}): Promise<void> {
    this._constraints = { ...constraints };
    if (constraints.sampleRate !== undefined) this._settings.sampleRate = constraints.sampleRate;
    if (constraints.channelCount !== undefined) this._settings.channelCount = constraints.channelCount;
    if (constraints.width !== undefined) this._settings.width = constraints.width;
    if (constraints.height !== undefined) this._settings.height = constraints.height;
    if (constraints.frameRate !== undefined) this._settings.frameRate = constraints.frameRate;
  }

  clone(): MediaStreamTrack {
    const copy = new MediaStreamTrack(
      this.kind,
      this.label,
      { ...this._settings },
      { ...this._constraints },
      null,
    );
    copy._enabled = this._enabled;
    copy._muted = this._muted;
    copy._readyState = this._readyState;
    copy.contentHint = this.contentHint;
    if (this._readyState === "live") {
      if (this.kind === "audio") {
        const fwd: AudioTrackSink = (ch, rate, ts) => copy._pushAudio(ch, rate, ts);
        this._addAudioSink(fwd);
        copy._onStop = () => this._removeAudioSink(fwd);
      } else {
        const fwd: VideoTrackSink = (frame) => copy._pushVideo(frame.clone());
        this._addVideoSink(fwd);
        copy._onStop = () => this._removeVideoSink(fwd);
      }
    }
    return copy;
  }

  stop(): void {
    if (this._readyState === "ended") return;
    this._readyState = "ended";
    this._audioSinks = [];
    this._videoSinks = [];
    const fn = this._onStop;
    this._onStop = null;
    if (fn !== null) fn();
    const ev = new Event("ended");
    if (this.onended !== null) this.onended(ev);
    this.dispatchEvent(ev);
  }

  _setMuted(muted: boolean): void {
    if (this._muted === muted) return;
    this._muted = muted;
    const ev = new Event(muted ? "mute" : "unmute");
    if (muted && this.onmute !== null) this.onmute(ev);
    if (!muted && this.onunmute !== null) this.onunmute(ev);
    this.dispatchEvent(ev);
  }

  _addAudioSink(sink: AudioTrackSink): void {
    if (this._readyState !== "live") return;
    if (this._audioSinks.indexOf(sink) < 0) this._audioSinks.push(sink);
  }

  _removeAudioSink(sink: AudioTrackSink): void {
    const idx = this._audioSinks.indexOf(sink);
    if (idx >= 0) this._audioSinks.splice(idx, 1);
  }

  _pushAudio(channels: Float32Array[], sampleRate: number, timestampUs: number): void {
    if (this._readyState !== "live" || this._audioSinks.length === 0) return;
    let payload = channels;
    if (!this._enabled || this._muted) {
      payload = channels.map((c) => new Float32Array(c.length));
    }
    const list = this._audioSinks.slice();
    for (let i = 0; i < list.length; i++) {
      list[i]!(payload, sampleRate, timestampUs);
    }
  }

  _addVideoSink(sink: VideoTrackSink): void {
    if (this._readyState !== "live") return;
    if (this._videoSinks.indexOf(sink) < 0) this._videoSinks.push(sink);
  }

  _removeVideoSink(sink: VideoTrackSink): void {
    const idx = this._videoSinks.indexOf(sink);
    if (idx >= 0) this._videoSinks.splice(idx, 1);
  }

  _pushVideo(frame: VideoFrame): void {
    if (this._readyState !== "live" || !this._enabled || this._muted || this._videoSinks.length === 0) {
      frame.close();
      return;
    }
    const list = this._videoSinks.slice();
    for (let i = 0; i < list.length; i++) {
      const f = i === list.length - 1 ? frame : frame.clone();
      list[i]!(f);
    }
  }
}

export interface MediaStreamTrackEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  track: MediaStreamTrack;
}

export class MediaStreamTrackEvent extends Event {
  readonly track: MediaStreamTrack;

  constructor(type: string, init: MediaStreamTrackEventInit) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.track = init.track;
  }
}

export class MediaStream extends EventTarget {
  readonly id: string;
  private _tracks: MediaStreamTrack[] = [];

  onaddtrack: ((ev: MediaStreamTrackEvent) => void) | null = null;
  onremovetrack: ((ev: MediaStreamTrackEvent) => void) | null = null;

  constructor(source?: MediaStream | MediaStreamTrack[]) {
    super();
    this.id = makeId();
    if (source instanceof MediaStream) {
      for (const track of source.getTracks()) this._tracks.push(track);
    } else if (Array.isArray(source)) {
      for (const track of source) {
        if (this._tracks.indexOf(track) < 0) this._tracks.push(track);
      }
    }
  }

  get active(): boolean {
    for (let i = 0; i < this._tracks.length; i++) {
      if (this._tracks[i]!.readyState === "live") return true;
    }
    return false;
  }

  getTracks(): MediaStreamTrack[] {
    return this._tracks.slice();
  }

  getAudioTracks(): MediaStreamTrack[] {
    return this._tracks.filter((t) => t.kind === "audio");
  }

  getVideoTracks(): MediaStreamTrack[] {
    return this._tracks.filter((t) => t.kind === "video");
  }

  getTrackById(trackId: string): MediaStreamTrack | null {
    for (let i = 0; i < this._tracks.length; i++) {
      if (this._tracks[i]!.id === trackId) return this._tracks[i]!;
    }
    return null;
  }

  addTrack(track: MediaStreamTrack): void {
    if (this._tracks.indexOf(track) >= 0) return;
    this._tracks.push(track);
    const ev = new MediaStreamTrackEvent("addtrack", { track });
    if (this.onaddtrack !== null) this.onaddtrack(ev);
    this.dispatchEvent(ev);
  }

  removeTrack(track: MediaStreamTrack): void {
    const idx = this._tracks.indexOf(track);
    if (idx < 0) return;
    this._tracks.splice(idx, 1);
    const ev = new MediaStreamTrackEvent("removetrack", { track });
    if (this.onremovetrack !== null) this.onremovetrack(ev);
    this.dispatchEvent(ev);
  }

  clone(): MediaStream {
    return new MediaStream(this._tracks.map((t) => t.clone()));
  }
}

export class MediaDeviceInfo {
  readonly deviceId: string;
  readonly kind: MediaDeviceKind;
  readonly label: string;
  readonly groupId: string;

  constructor(deviceId: string, kind: MediaDeviceKind, label: string, groupId: string = "") {
    this.deviceId = deviceId;
    this.kind = kind;
    this.label = label;
    this.groupId = groupId;
  }

  toJSON(): { deviceId: string; kind: MediaDeviceKind; label: string; groupId: string } {
    return {
      deviceId: this.deviceId,
      kind: this.kind,
      label: this.label,
      groupId: this.groupId,
    };
  }
}

function parseDeviceId(id?: string): number {
  if (id === undefined || id === "" || id === "default") return 0;
  const n = Number(id);
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

function startAudioCaptureTrack(constraints: MediaTrackConstraints): MediaStreamTrack {
  const sampleRate = constraints.sampleRate ?? 48000;
  const channelCount = constraints.channelCount ?? 1;
  const devId = parseDeviceId(constraints.deviceId);
  const handle = raw.captureOpen(devId, sampleRate, channelCount);
  if (handle === null) {
    throw new DOMException("Requested audio capture device not found or unavailable", "NotFoundError");
  }
  const chunkFrames = Math.max(128, Math.round(sampleRate / 50));
  const scratch = new Float32Array(chunkFrames * channelCount);
  let timestampUs = 0;
  let timer: ReturnType<typeof setInterval> | null = null;
  let stopped = false;

  const track = new MediaStreamTrack(
    "audio",
    constraints.deviceId ?? "default",
    { deviceId: constraints.deviceId ?? "default", sampleRate, channelCount },
    constraints,
    () => {
      stopped = true;
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
      raw.captureClose(handle);
    },
  );

  timer = setInterval(() => {
    if (stopped) return;
    const samples = raw.captureRead(handle, scratch);
    const frames = Math.floor(samples / channelCount);
    if (frames <= 0) return;
    const planes: Float32Array[] = [];
    for (let c = 0; c < channelCount; c++) {
      const plane = new Float32Array(frames);
      for (let i = 0; i < frames; i++) {
        plane[i] = scratch[i * channelCount + c] ?? 0;
      }
      planes.push(plane);
    }
    track._pushAudio(planes, sampleRate, timestampUs);
    timestampUs += Math.round((frames * 1_000_000) / sampleRate);
  }, 10);

  return track;
}

function startVideoCaptureTrack(constraints: MediaTrackConstraints): MediaStreamTrack {
  const width = constraints.width ?? 640;
  const height = constraints.height ?? 480;
  const frameRate = constraints.frameRate ?? 30;
  const devId = parseDeviceId(constraints.deviceId);
  const handle = raw.cameraOpen(devId, width, height, frameRate);
  if (handle === null) {
    throw new DOMException("Requested camera device not found or unavailable", "NotFoundError");
  }
  let buffer = new Uint8Array(Math.max(1, width * height * 4));
  const meta = new Float64Array(3);
  let timer: ReturnType<typeof setInterval> | null = null;
  let stopped = false;

  const track = new MediaStreamTrack(
    "video",
    constraints.deviceId ?? "default",
    { deviceId: constraints.deviceId ?? "default", width, height, frameRate },
    constraints,
    () => {
      stopped = true;
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
      raw.cameraClose(handle);
    },
  );

  const periodMs = Math.max(8, Math.round(1000 / Math.max(1, frameRate)));
  timer = setInterval(() => {
    if (stopped) return;
    const status = raw.cameraRead(handle, buffer, meta);
    const w = Math.floor(meta[0] ?? 0);
    const h = Math.floor(meta[1] ?? 0);
    const ts = Math.floor(meta[2] ?? 0);
    if (status < 0 && w > 0 && h > 0) {
      buffer = new Uint8Array(w * h * 4);
      return;
    }
    if (status <= 0 || w <= 0 || h <= 0) return;
    const frameBytes = buffer.slice(0, w * h * 4);
    const frame = new VideoFrame(frameBytes, {
      format: "RGBA",
      codedWidth: w,
      codedHeight: h,
      timestamp: ts,
    });
    track._pushVideo(frame);
  }, periodMs);

  return track;
}

export class MediaDevices extends EventTarget {
  ondevicechange: ((ev: Event) => void) | null = null;

  getSupportedConstraints(): MediaTrackSupportedConstraints {
    return {
      deviceId: true,
      groupId: true,
      sampleRate: true,
      channelCount: true,
      width: true,
      height: true,
      frameRate: true,
      echoCancellation: false,
      noiseSuppression: false,
      autoGainControl: false,
    };
  }

  async enumerateDevices(): Promise<MediaDeviceInfo[]> {
    const entries = raw.deviceList();
    const out: MediaDeviceInfo[] = [];
    for (let i = 0; i < entries.length; i++) {
      const parts = entries[i]!.split("\t");
      const kind = parts[0] as MediaDeviceKind;
      const id = parts[1] ?? "";
      const label = parts[2] ?? "";
      if (kind === "audioinput" || kind === "audiooutput" || kind === "videoinput") {
        out.push(new MediaDeviceInfo(id, kind, label, ""));
      }
    }
    return out;
  }

  async getUserMedia(constraints: MediaStreamConstraints = {}): Promise<MediaStream> {
    const wantAudio = constraints.audio !== undefined && constraints.audio !== false;
    const wantVideo = constraints.video !== undefined && constraints.video !== false;
    if (!wantAudio && !wantVideo) {
      throw new TypeError("Failed to execute 'getUserMedia' on 'MediaDevices': At least one of audio and video must be requested");
    }
    const tracks: MediaStreamTrack[] = [];
    try {
      if (wantAudio) {
        const audioOpts: MediaTrackConstraints = typeof constraints.audio === "object" && constraints.audio !== null
          ? constraints.audio
          : {};
        tracks.push(startAudioCaptureTrack(audioOpts));
      }
      if (wantVideo) {
        const videoOpts: MediaTrackConstraints = typeof constraints.video === "object" && constraints.video !== null
          ? constraints.video
          : {};
        tracks.push(startVideoCaptureTrack(videoOpts));
      }
    } catch (err) {
      for (const t of tracks) t.stop();
      throw err;
    }
    return new MediaStream(tracks);
  }
}

export const mediaDevices = new MediaDevices();
