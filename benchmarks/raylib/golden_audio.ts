// The audio half of the gfx gate, on its own because a device is not a
// screen: `golden.sh` runs it natively after `golden.ts`, and a machine
// without an audio device skips the device half rather than fails. The
// browser gate runs it in a page as well, where the device is a Web Audio
// worklet; `docs/design/raylib.md` "How it is checked" has the shape.
//
//     ferrits run benchmarks/raylib/golden_audio.ts

import { audio, Stream, Wave, Music } from "@ferrits/raylib";
import { wav } from "../../examples/raylib/wav.ts";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

// ================================================================ the audio
//
// A `Wave` is samples in ordinary memory and needs no device, so the decoding
// is checked always. Everything below it needs one, and a machine without an
// audio device skips rather than fails, for the reason the display guard in
// `golden.sh` gives.

{
  const samples = new Int16Array(1000);
  for (let i = 0; i < samples.length; i++) {
    samples[i] = Math.round(Math.sin((i / 40) * Math.PI * 2) * 20000);
  }
  const w = Wave.fromMemory(".wav", wav(samples, 22050, 1));
  check("a wave written here decodes", `${w.frameCount}`, "1000");
  check("at the rate it was written", `${w.sampleRate}`, "22050");
  check("with the channels it was written", `${w.channels}`, "1");
  // Back out as floats in [-1, 1], which is the other direction of the same
  // marshalling: 20000 of 32767 is 0.61.
  const back = w.samples;
  check("and its samples come back as floats",
        `${back.length}`, "1000");
  check("scaled into minus one to one",
        `${Math.abs(back[10]! - samples[10]! / 32767) < 1e-3}`, "true");

  const stereo = Wave.fromMemory(".wav", wav(new Int16Array(400), 44100, 2));
  check("a stereo wave is half as many frames as samples",
        `${stereo.frameCount}`, "200");
  stereo.unload();
  w.unload();
}

{
  let device = "";
  try {
    audio.open();
  } catch (e) {
    device = (e as Error).message;
  }
  if (device !== "") {
    console.log(`      no audio device, skipping the rest: ${device}`);
  } else {
    const samples = new Int16Array(2205);
    for (let i = 0; i < samples.length; i++) {
      samples[i] = Math.round(Math.sin((i / 50) * Math.PI * 2) * 12000);
    }
    const w = Wave.fromMemory(".wav", wav(samples, 22050, 1));
    const sound = w.toSound();
    // Not 2205: `LoadSoundFromWave` resamples to whatever the device runs at,
    // so the frame count is the device's and not the file's. What survives is
    // the duration, which is what a program actually asks about.
    check("a sound loads from a wave", `${sound.frameCount > 0}`, "true");
    check("and lasts as long as the wave did",
          `${Math.abs(sound.frameCount / 48000 - 0.1) < 0.02
             || Math.abs(sound.frameCount / 44100 - 0.1) < 0.02}`, "true");
    check("and is not playing before it is played", `${sound.playing}`, "false");
    sound.play({ volume: 0 });
    check("and is playing after", `${sound.playing}`, "true");
    sound.stop();
    check("and stops", `${sound.playing}`, "false");

    // An alias shares the samples and has its own voice, which is what plays
    // the same footstep six times at once without six copies of it. Unloading
    // it must give back the voice and not the samples: this whole block
    // aborting on a double free is what says it did.
    const other = sound.alias();
    check("an alias is the same length", `${other.frameCount}`, `${sound.frameCount}`);
    check("and knows it shares its samples", `${other.shared}`, "true");
    check("where the sound it came from does not", `${sound.shared}`, "false");
    other.unload();

    // The stream, which is the pull-shaped replacement for the audio callback
    // this binding refuses. Silence, because a gate should not make a noise.
    const s = Stream.create(22050, 16, 1);
    check("a stream is not playing before it is", `${s.playing}`, "false");
    s.play();
    check("and is after", `${s.playing}`, "true");
    const chunk = new Int16Array(512);
    s.write(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.length * 2),
            chunk.length);
    check("and takes a chunk without complaining", `${s.playing}`, "true");
    s.stop();
    s.unload();

    // Music, which is decoded as it plays and needs `update` every frame.
    const music = Music.fromMemory(".wav", wav(samples, 22050, 1));
    check("music knows how long it is", `${music.length.toFixed(1)}`, "0.1");
    music.looping = true;
    music.play({ volume: 0 });
    music.update();
    check("and plays", `${music.playing}`, "true");
    // The position is what the device has taken, on its own clock: a thread
    // natively and a worklet asking the page in a browser. Everything above
    // holds with a device that never asks for a sample.
    const began = performance.now();
    while (music.position === 0 && performance.now() - began < 2000) {
      await new Promise((resolve) => setTimeout(resolve, 10));
      music.update();
    }
    check("and the device takes its samples", `${music.position > 0}`, "true");
    music.stop();
    music.unload();

    sound.unload();
    w.unload();
    audio.close();
  }
}

console.log(failures === 0 ? "\ngolden audio: ok" : `\ngolden audio: ${failures} failed`);
if (failures > 0) process.exit(1);
