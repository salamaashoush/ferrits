import { strictEqual } from "node:assert";
import { MediaStream, MediaStreamTrack, MediaRecorder, type BlobEvent } from "tsllvm:media";
import { VideoFrame } from "tsllvm:webcodecs";
import { AudioContext } from "tsllvm:audio";

async function main(): Promise<void> {
  // 1. navigator.mediaDevices.enumerateDevices() & supported constraints
  const constraints = navigator.mediaDevices.getSupportedConstraints();
  strictEqual(constraints.sampleRate, true);
  strictEqual(constraints.width, true);
  const devices = await navigator.mediaDevices.enumerateDevices();
  strictEqual(Array.isArray(devices), true);

  // 2. MediaRecorder.isTypeSupported
  strictEqual(MediaRecorder.isTypeSupported("video/webm"), true);
  strictEqual(MediaRecorder.isTypeSupported("video/webm;codecs=vp8,opus"), true);
  strictEqual(MediaRecorder.isTypeSupported("video/webm;codecs=vp9,opus"), true);
  strictEqual(MediaRecorder.isTypeSupported("audio/webm;codecs=opus"), true);
  strictEqual(MediaRecorder.isTypeSupported("video/invalid-nope"), false);

  // 3. Synthetic audio + video tracks -> MediaRecorder -> valid WebM/EBML Blob!
  const audioTrack = new MediaStreamTrack("audio", "test-mic", { sampleRate: 48000, channelCount: 1 });
  const videoTrack = new MediaStreamTrack("video", "test-cam", { width: 32, height: 24, frameRate: 30 });
  const stream = new MediaStream([audioTrack, videoTrack]);
  strictEqual(stream.active, true);
  strictEqual(stream.getAudioTracks().length, 1);
  strictEqual(stream.getVideoTracks().length, 1);
  strictEqual(stream.getTrackById(audioTrack.id) === audioTrack, true);

  const recorder = new MediaRecorder(stream, { mimeType: "video/webm;codecs=vp8,opus" });
  const blobs: Blob[] = [];
  let started = false;
  const stopped = new Promise<void>((resolve) => {
    recorder.onstart = () => { started = true; };
    recorder.ondataavailable = (ev: BlobEvent) => {
      if (ev.data.size > 0) blobs.push(ev.data);
    };
    recorder.onstop = () => resolve();
  });

  recorder.start();
  strictEqual(started, true);
  strictEqual(recorder.state, "recording");

  // Push 40ms of 440Hz sine audio + 3 VP8 video frames
  const pcm = new Float32Array(960);
  for (let i = 0; i < pcm.length; i++) pcm[i] = Math.sin((2 * Math.PI * 440 * i) / 48000) * 0.25;
  audioTrack._pushAudio([pcm], 48000, 0);
  audioTrack._pushAudio([pcm], 48000, 20_000);

  const rgba = new Uint8Array(32 * 24 * 4);
  rgba.fill(180);
  for (let f = 0; f < 3; f++) {
    const frame = new VideoFrame(rgba, {
      format: "RGBA",
      codedWidth: 32,
      codedHeight: 24,
      timestamp: f * 33_333,
    });
    videoTrack._pushVideo(frame);
  }

  recorder.stop();
  await stopped;
  strictEqual(recorder.state, "inactive");

  let totalBytes = 0;
  for (const b of blobs) totalBytes += b.size;
  strictEqual(totalBytes > 64, true);

  // Verify EBML magic bytes (0x1A 0x45 0xDF 0xA3) at start of recorded WebM
  const firstBytes = new Uint8Array(await blobs[0]!.arrayBuffer());
  strictEqual(firstBytes[0], 0x1a);
  strictEqual(firstBytes[1], 0x45);
  strictEqual(firstBytes[2], 0xdf);
  strictEqual(firstBytes[3], 0xa3);

  // 4. Web Audio 4 Media nodes on a silent AudioContext
  const ctx = new AudioContext({ sinkId: { type: "none" }, sampleRate: 48000 });
  const dest = ctx.createMediaStreamDestination();
  strictEqual(dest.stream.getAudioTracks().length, 1);
  const srcStream = ctx.createMediaStreamSource(stream);
  strictEqual(srcStream.mediaStream === stream, true);
  const srcTrack = ctx.createMediaStreamTrackSource(audioTrack);
  const el = { srcObject: stream };
  const srcEl = ctx.createMediaElementSource(el);
  strictEqual(srcEl.mediaElement === el, true);
  srcStream.connect(dest);
  srcTrack.connect(dest);
  srcEl.connect(dest);

  audioTrack.stop();
  videoTrack.stop();
  strictEqual(stream.active, false);
  await ctx.close();
  console.log("media capture & recorder: ok");
}

await main();
