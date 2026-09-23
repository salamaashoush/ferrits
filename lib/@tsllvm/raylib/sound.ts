// Sound and music.
//
// The difference is where the samples are: a `Sound` is decoded into memory
// once and played from there, a `Music` is decoded as it plays. A footstep is
// a `Sound` and a soundtrack is a `Music`, and getting it the other way round
// is either a stutter or a hundred megabytes of RAM.
//
// **There is no audio callback here, and that is deliberate.** raylib exposes
// one, but miniaudio calls it on its own thread, and a closure in this runtime
// is reference-counted by a scheduler that is not thread-safe: calling one
// from there would be a data race on the count, which is a use-after-free some
// of the time. What replaces it is `Stream`, which is the same capability
// pull-shaped: the frame loop asks whether the buffer wants more and writes
// it, on the thread everything else here runs on.

import * as raw from "./raw/audio";
import * as T from "./raw/types";

class AudioApi {
  /// Opens the device. Throws where there is none, rather than playing into
  /// nothing.
  open(): void { raw.initAudioDevice(); }
  close(): void { raw.closeAudioDevice(); }
  get isOpen(): boolean { return raw.isAudioDeviceReady(); }
  /// Everything, at once. `0` to `1`.
  set volume(v: number) { raw.setMasterVolume(v); }
  get volume(): number { return raw.getMasterVolume(); }
}

export interface PlayOptions {
  /// `0` to `1`, or above it to make something louder than it was recorded.
  volume?: number;
  /// `1` is as recorded, `2` an octave up, `0.5` an octave down. Playback
  /// speed and pitch together, which is what a sampler does.
  pitch?: number;
  /// `-1` full left, `0` centre, `1` full right.
  pan?: number;
}

export class Sound {
  readonly raw: T.Sound;
  /// Whether this shares another sound's samples, which is what `alias`
  /// answers. It decides which of raylib's two unloads this one is: an alias
  /// gives back its own voice and **not** the samples, because those belong
  /// to the sound it came from.
  readonly shared: boolean;

  constructor(raw: T.Sound, shared = false) {
    this.raw = raw;
    this.shared = shared;
  }

  /// WAV, OGG, MP3, QOA, FLAC, XM and MOD are all compiled in. Throws naming
  /// the call where it did not load.
  static load(path: string): Sound { return new Sound(raw.loadSound(path)); }
  static fromWave(w: Wave): Sound { return new Sound(raw.loadSoundFromWave(w.raw)); }

  /// Another voice over the same samples, so the same footstep can be playing
  /// six times at once without six copies of it in memory. Each alias has its
  /// own volume, pitch and pan.
  alias(): Sound { return new Sound(raw.loadSoundAlias(this.raw), true); }

  play(opts: PlayOptions = {}): this {
    if (opts.volume !== undefined) raw.setSoundVolume(this.raw, opts.volume);
    if (opts.pitch !== undefined) raw.setSoundPitch(this.raw, opts.pitch);
    if (opts.pan !== undefined) raw.setSoundPan(this.raw, (opts.pan + 1) / 2);
    raw.playSound(this.raw);
    return this;
  }
  stop(): this { raw.stopSound(this.raw); return this; }
  pause(): this { raw.pauseSound(this.raw); return this; }
  resume(): this { raw.resumeSound(this.raw); return this; }
  get playing(): boolean { return raw.isSoundPlaying(this.raw); }

  set volume(v: number) { raw.setSoundVolume(this.raw, v); }
  set pitch(v: number) { raw.setSoundPitch(this.raw, v); }
  /// `-1` to `1`, which is more natural than raylib's `0` to `1` with `0.5` in
  /// the middle.
  set pan(v: number) { raw.setSoundPan(this.raw, (v + 1) / 2); }

  get frameCount(): number { return raw.getSoundFrameCount(this.raw); }

  /// **An alias unloads differently**, and getting it wrong is a double free
  /// rather than a leak: `UnloadSound` gives the sample data back and every
  /// alias points at the same data. raylib has `UnloadSoundAlias` for exactly
  /// this and leaves the choice to the caller; here the sound remembers which
  /// it is, so there is no choice to get wrong.
  unload(): void {
    if (this.shared) raw.unloadSoundAlias(this.raw);
    else raw.unloadSound(this.raw);
  }
}

/// The samples themselves, before they are a `Sound`: what a program that
/// generates or edits audio works on.
export class Wave {
  readonly raw: T.Wave;
  constructor(raw: T.Wave) { this.raw = raw; }

  static load(path: string): Wave { return new Wave(raw.loadWave(path)); }
  static fromMemory(fileType: string, data: Uint8Array): Wave {
    return new Wave(raw.loadWaveFromMemory(fileType, data, data.length));
  }

  get frameCount(): number { return raw.getWaveFrameCount(this.raw); }
  get sampleRate(): number { return raw.getWaveSampleRate(this.raw); }
  get channels(): number { return raw.getWaveChannels(this.raw); }

  /// Every sample as a float in `[-1, 1]`, interleaved by channel. A copy this
  /// runtime owns.
  get samples(): Float32Array { return raw.loadWaveSamples(this.raw); }

  copy(): Wave { return new Wave(raw.waveCopy(this.raw)); }
  crop(fromFrame: number, toFrame: number): this {
    raw.waveCrop(this.raw, fromFrame, toFrame);
    return this;
  }
  /// Resample and requantise: 44100 stereo 16-bit is the usual target.
  format(sampleRate: number, sampleSize: number, channels: number): this {
    raw.waveFormat(this.raw, sampleRate, sampleSize, channels);
    return this;
  }
  save(path: string): boolean { return raw.exportWave(this.raw, path); }
  toSound(): Sound { return Sound.fromWave(this); }
  unload(): void { raw.unloadWave(this.raw); }
}

export class Music {
  readonly raw: T.Music;
  constructor(raw: T.Music) { this.raw = raw; }

  static load(path: string): Music { return new Music(raw.loadMusicStream(path)); }
  static fromMemory(fileType: string, data: Uint8Array): Music {
    return new Music(raw.loadMusicStreamFromMemory(fileType, data, data.length));
  }

  /// **Call `update` once a frame while it is playing.** A stream is decoded
  /// as it goes, and this is what refills the buffer; without it the music
  /// stops after a fraction of a second. `frame()` in `./loop.ts` does not do
  /// it for you, because it does not know which music is yours.
  update(): this { raw.updateMusicStream(this.raw); return this; }

  play(opts: PlayOptions = {}): this {
    if (opts.volume !== undefined) raw.setMusicVolume(this.raw, opts.volume);
    if (opts.pitch !== undefined) raw.setMusicPitch(this.raw, opts.pitch);
    if (opts.pan !== undefined) raw.setMusicPan(this.raw, (opts.pan + 1) / 2);
    raw.playMusicStream(this.raw);
    return this;
  }
  stop(): this { raw.stopMusicStream(this.raw); return this; }
  pause(): this { raw.pauseMusicStream(this.raw); return this; }
  resume(): this { raw.resumeMusicStream(this.raw); return this; }
  seek(seconds: number): this { raw.seekMusicStream(this.raw, seconds); return this; }

  get playing(): boolean { return raw.isMusicStreamPlaying(this.raw); }
  get length(): number { return raw.getMusicTimeLength(this.raw); }
  get position(): number { return raw.getMusicTimePlayed(this.raw); }
  /// How far through, `0` to `1`, which is what a progress bar wants.
  get progress(): number {
    const total = raw.getMusicTimeLength(this.raw);
    return total > 0 ? raw.getMusicTimePlayed(this.raw) / total : 0;
  }

  set looping(v: boolean) { raw.setMusicLooping(this.raw, v); }
  get looping(): boolean { return raw.getMusicLooping(this.raw); }
  set volume(v: number) { raw.setMusicVolume(this.raw, v); }
  set pitch(v: number) { raw.setMusicPitch(this.raw, v); }
  set pan(v: number) { raw.setMusicPan(this.raw, (v + 1) / 2); }

  unload(): void { raw.unloadMusicStream(this.raw); }
}

/// Samples a program generates itself: a synthesiser, a tracker, a bleep whose
/// pitch is a number the game is holding.
///
/// Pull-shaped rather than a callback, for the reason at the top of this file.
/// The frame loop asks `wants` and writes what it wants:
///
///     const s = Stream.create(44100, 16, 1);
///     s.play();
///     await frame(() => {
///       while (s.wants) s.write(nextChunk());
///     });
export class Stream {
  readonly raw: T.AudioStream;
  constructor(raw: T.AudioStream) { this.raw = raw; }

  static create(sampleRate = 44100, sampleSize = 16, channels = 1): Stream {
    return new Stream(raw.loadAudioStream(sampleRate, sampleSize, channels));
  }

  /// Whether a buffer has been consumed and wants refilling. Ask every frame.
  get wants(): boolean { return raw.isAudioStreamProcessed(this.raw); }

  /// `Int16Array` for 16-bit, `Float32Array` for 32-bit float, interleaved by
  /// channel. The bytes go straight to the device.
  write(samples: Uint8Array, frameCount: number): this {
    raw.updateAudioStream(this.raw, samples, frameCount);
    return this;
  }

  play(): this { raw.playAudioStream(this.raw); return this; }
  stop(): this { raw.stopAudioStream(this.raw); return this; }
  pause(): this { raw.pauseAudioStream(this.raw); return this; }
  resume(): this { raw.resumeAudioStream(this.raw); return this; }
  get playing(): boolean { return raw.isAudioStreamPlaying(this.raw); }
  set volume(v: number) { raw.setAudioStreamVolume(this.raw, v); }
  set pitch(v: number) { raw.setAudioStreamPitch(this.raw, v); }
  set pan(v: number) { raw.setAudioStreamPan(this.raw, (v + 1) / 2); }

  unload(): void { raw.unloadAudioStream(this.raw); }
}

export const audio = new AudioApi();
