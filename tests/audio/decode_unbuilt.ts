// What decodeAudioData refuses by name rather than answering differently
// from a page, which decodes it: AAC ELD, held to the message naming it.
// oracle: none

// From libfdk-aac: 0.1 s of a 440 Hz tone at 48 kHz as AAC ELD with no
// low-delay SBR in MP4.
const ELD_MP4 = "AAAAHGZ0eXBNNEEgAAAAAE00QSBtcDQyaXNvbQAAAlVtb292AAAAbG12aGQAAAAAAAAAAAAAAAAAALuAAAAUAAABAAABAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAAAB4XRyYWsAAABcdGtoZAAAAAMAAAAAAAAAAAAAAAEAAAAAAAAUAAAAAAAAAAAAAAAAAAEAAAAAAQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAX1tZGlhAAAAIG1kaGQAAAAAAAAAAAAAAAAAALuAAAAUAFXEAAAAAAAkaGRscgAAAAAAAAAAc291bgAAAAAAAAAAAAAAAHNuZAAAAAExbWluZgAAABBzbWhkAAAAAAAAAAAAAAAkZGluZgAAABxkcmVmAAAAAAAAAAEAAAAMdXJsIAAAAAEAAAD1c3RibAAAAGlzdHNkAAAAAAAAAAEAAABZbXA0YQAAAAAAAAABAAAAAAAAAAAAAQAQAAAAALuAAAAAAAA1ZXNkcwAAAAADgICAJAABAASAgIAWQBUAAAAAAfQAAAH0AAWAgIAE+OYgAAaAgIABAgAAABhzdHRzAAAAAAAAAAEAAAAKAAACAAAAABxzdHNjAAAAAAAAAAEAAAABAAAACgAAAAEAAAA8c3RzegAAAAAAAAAAAAAACgAAAEIAAAA/AAAAQAAAAEAAAABAAAAAQAAAAEAAAABAAAAAQAAAAEMAAAAUc3RjbwAAAAAAAAABAAACeQAAAoxtZGF0l27QxSRpQCHWiAaC3TIluoMQhARGswW4LABExtJW9ATKiXzcMmQXjczh8Y503/qpY45tY9zK5U2fXs8LDpOk4wSciW7QyQUC/MFCVbqFnE8fXV3BlMxHK68j7nwpLyzoaDvEQg5MxaL4TmjsK570m/3Lb4yWzmsqllkBQRqAhS0ogW7QhQcBWUFulUMj1UREkjdeTPvCf4YP4nBHhvnsj0rBkIbSUAXMfmNfZycr4VkjC2A8QpaWlpaWlpaWlpaWlIlu0okEna/oZRdIt1a1yAQAeG/GkgwCWX35LiHlqXOWfMcSg79uLiUk45YpqK0Iz2OGn0jEDDvmIUtLS0tLS0qLbs7GFwENCDgeSDTu8vkyNasQ9H+dyXUtNU13n3erubbSqLU+FU08krQSnl1dKoWggDrCSXvz3bpJJQtcAQpQhm7QSAW5L6YAW6ZZyJ6Sx2RIUjMyhPlH0GJ8hzZGUaWA6SjfWsaYVNXgSAjXfPABIhS0tLS0tLS0tLS0tLS0oIpu1ocDiI215FKWHS3VrXIBAByz+5qJRLI6ol4I5sR6lPlSFzVpuYbk29GeXW42h2g4anDK/p9IxAw3i2oABACJbtAoBbeOOoqgS3SpHRWO1ucqAMQ7Z6QJYfE2NIp/iLc1NEatdz7WfPGEf3FxClpaWlpaWlpaWlpaWlpaWlpQiG7SSAUJciqohNdWtYgEcEQS1393MRNDI5vhhHo31iJ+VqtQq2J+Ic6nDFJttM0Xp/DkLftIaSMCFLS0tLS0oJlu0MUkaUAnj6/WGABLc1jXTBL4+IhUvn+m8+cvkRHJpBxZM4HT4xUIfmOXu3ffWeIbyvnRW0VMSOZbfKdcCFLEU6w=";

function bytesOf(base64: string): ArrayBuffer {
  const text = atob(base64);
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out.buffer;
}

const cases: [string, string, string][] = [
  ["aac eld in mp4", ELD_MP4, "ER AAC ELD"],
];
let failed = 0;
for (const [name, file, format] of cases) {
  const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 1, sampleRate: 48000 });
  const want = `Unable to decode audio data: ${format} is not built yet`;
  try {
    await ctx.decodeAudioData(bytesOf(file));
    console.log(name, "decoded");
    failed++;
  } catch (e) {
    const got = (e as DOMException).name + ": " + (e as Error).message;
    console.log(name, got);
    if (got !== `EncodingError: ${want}`) failed++;
  }
}
console.log(failed === 0 ? "decode unbuilt: ok" : `decode unbuilt: ${failed} wrong`);
