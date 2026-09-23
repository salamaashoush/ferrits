// A WAV file in memory, so an example needs no audio beside it.
//
// raylib decodes seven formats and the simplest of them is 44 bytes of header
// and then the samples. `Wave.fromMemory(".wav", wav(samples, rate, 1))` hands
// raylib's own decoder a buffer this program wrote, which is what lets
// `tetris.ts` have a sound per event and `bestiary.ts` have music, from a
// clone with nothing in it but source.
//
// It is a file of its own because three things wanted it: two examples and
// `benchmarks/raylib/golden.ts`, which checks that what comes back out of raylib
// is what went in.

/// 16-bit PCM, `channels` interleaved. `samples` is frames times channels
/// long, so a stereo second at 22050 is 44100 entries.
export function wav(samples: Int16Array, rate: number, channels = 1): Uint8Array {
  const bytes = samples.length * 2;
  const out = new Uint8Array(44 + bytes);
  const put = (at: number, s: string): void => {
    for (let i = 0; i < s.length; i++) out[at + i] = s.charCodeAt(i);
  };
  const u32 = (at: number, v: number): void => {
    out[at] = v & 255;
    out[at + 1] = (v >> 8) & 255;
    out[at + 2] = (v >> 16) & 255;
    out[at + 3] = (v >> 24) & 255;
  };
  const u16 = (at: number, v: number): void => {
    out[at] = v & 255;
    out[at + 1] = (v >> 8) & 255;
  };
  put(0, "RIFF");
  u32(4, 36 + bytes);
  put(8, "WAVEfmt ");
  u32(16, 16);                    // the size of this header
  u16(20, 1);                     // PCM, uncompressed
  u16(22, channels);
  u32(24, rate);
  u32(28, rate * channels * 2);   // bytes per second
  u16(32, channels * 2);          // bytes per frame
  u16(34, 16);                    // bits per sample
  put(36, "data");
  u32(40, bytes);
  for (let i = 0; i < samples.length; i++) {
    const v = samples[i]!;
    out[44 + i * 2] = v & 255;
    out[44 + i * 2 + 1] = (v >> 8) & 255;
  }
  return out;
}
