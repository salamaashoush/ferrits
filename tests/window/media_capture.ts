import { strictEqual } from "node:assert";
import {
  MediaStream,
  MediaStreamTrack,
  MediaRecorder,
  MediaStreamTrackProcessor,
  MediaStreamTrackGenerator,
  type BlobEvent,
} from "ferrits:media";
import { VideoFrame, AudioData } from "ferrits:webcodecs";
import { AudioContext } from "ferrits:audio";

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

  // 4. HDR PQ & HLG 10-bit VideoFrame -> SDR RGBA linear-light tone mapping
  const make10BitFrame = (yVal: number, transfer: "pq" | "hlg"): VideoFrame => {
    const w = 8;
    const h = 8;
    const yPlane = new Uint16Array(w * h);
    const uPlane = new Uint16Array((w / 2) * (h / 2));
    const vPlane = new Uint16Array((w / 2) * (h / 2));
    yPlane.fill(yVal);
    uPlane.fill(512);
    vPlane.fill(512);
    const buf = new Uint8Array(yPlane.byteLength + uPlane.byteLength + vPlane.byteLength);
    buf.set(new Uint8Array(yPlane.buffer), 0);
    buf.set(new Uint8Array(uPlane.buffer), yPlane.byteLength);
    buf.set(new Uint8Array(vPlane.buffer), yPlane.byteLength + uPlane.byteLength);
    return new VideoFrame(buf, {
      format: "I420P10",
      codedWidth: w,
      codedHeight: h,
      timestamp: 0,
      colorSpace: { primaries: "bt2020", transfer, matrix: "bt2020-ncl", fullRange: false },
    });
  };
  const pqMid = make10BitFrame(512, "pq");
  const pqPeak = make10BitFrame(900, "pq");
  const pqMidOut = new Uint8Array(8 * 8 * 4);
  const pqPeakOut = new Uint8Array(8 * 8 * 4);
  await pqMid.copyTo(pqMidOut, { format: "RGBA", colorSpace: "srgb" });
  await pqPeak.copyTo(pqPeakOut, { format: "RGBA", colorSpace: "srgb" });
  // Tone-mapped PQ peak must be brighter than mid and valid opaque SDR
  strictEqual(pqMidOut[3], 255);
  strictEqual(pqPeakOut[3], 255);
  strictEqual(pqMidOut[0]! > 40 && pqMidOut[0]! < 245, true);
  strictEqual(pqPeakOut[0]! > pqMidOut[0]!, true);
  pqMid.close();
  pqPeak.close();

  const hlgFrame = make10BitFrame(768, "hlg");
  const hlgOut = new Uint8Array(8 * 8 * 4);
  await hlgFrame.copyTo(hlgOut, { format: "RGBA", colorSpace: "srgb" });
  strictEqual(hlgOut[3], 255);
  strictEqual(hlgOut[0]! > 100 && hlgOut[0]! <= 255, true);
  hlgFrame.close();

  // 5. MediaRecorder: VP9 + 44.1 kHz audio resampling + pause/resume/requestData
  const audio44 = new MediaStreamTrack("audio", "mic-44k", { sampleRate: 44100, channelCount: 1 });
  const videoVp9 = new MediaStreamTrack("video", "cam-vp9", { width: 32, height: 24, frameRate: 30 });
  const stream2 = new MediaStream([audio44, videoVp9]);
  const rec2 = new MediaRecorder(stream2, { mimeType: "video/webm;codecs=vp9,opus" });
  const chunks2: Blob[] = [];
  let pausedFired = false;
  let resumedFired = false;
  const done2 = new Promise<void>((resolve) => {
    rec2.onpause = () => { pausedFired = true; };
    rec2.onresume = () => { resumedFired = true; };
    rec2.ondataavailable = (ev: BlobEvent) => { if (ev.data.size > 0) chunks2.push(ev.data); };
    rec2.onstop = () => resolve();
  });
  rec2.start();
  const pcm44 = new Float32Array(882); // 20ms @ 44.1 kHz -> resampled to 48 kHz for Opus
  for (let i = 0; i < pcm44.length; i++) pcm44[i] = Math.sin((2 * Math.PI * 330 * i) / 44100) * 0.2;
  audio44._pushAudio([pcm44], 44100, 0);
  videoVp9._pushVideo(new VideoFrame(rgba, { format: "RGBA", codedWidth: 32, codedHeight: 24, timestamp: 0 }));
  rec2.pause();
  strictEqual(rec2.state, "paused");
  strictEqual(pausedFired, true);
  // Frames pushed while paused are ignored cleanly
  audio44._pushAudio([pcm44], 44100, 20_000);
  rec2.resume();
  strictEqual(rec2.state, "recording");
  strictEqual(resumedFired, true);
  audio44._pushAudio([pcm44], 44100, 60_000);
  videoVp9._pushVideo(new VideoFrame(rgba, { format: "RGBA", codedWidth: 32, codedHeight: 24, timestamp: 66_666 }));
  rec2.requestData();
  rec2.stop();
  await done2;
  let bytes2 = 0;
  for (const b of chunks2) bytes2 += b.size;
  strictEqual(bytes2 > 64, true);
  audio44.stop();
  videoVp9.stop();

  // 6. Web Audio 4 Media nodes on a silent AudioContext (including teardown on stop/close)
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

  // 7. MediaStreamTrackGenerator + MediaStreamTrackProcessor (video & audio insertable streams)
  const vGen = new MediaStreamTrackGenerator({ kind: "video" });
  const vProc = new MediaStreamTrackProcessor({ track: vGen, maxBufferSize: 2 });
  const vWriter = vGen.writable.getWriter();
  const vReader = vProc.readable.getReader();
  const vPx = new Uint8Array(8 * 8 * 4);
  for (let i = 0; i < 8 * 8; i++) {
    vPx[i * 4] = 90;
    vPx[i * 4 + 1] = 180;
    vPx[i * 4 + 2] = 45;
    vPx[i * 4 + 3] = 255;
  }
  await vWriter.write(new VideoFrame(vPx, { format: "RGBA", codedWidth: 8, codedHeight: 8, timestamp: 1234 }));
  const vRead = await vReader.read();
  strictEqual(vRead.done, false);
  strictEqual(vRead.value instanceof VideoFrame, true);
  const gotVf = vRead.value as VideoFrame;
  strictEqual(gotVf.codedWidth, 8);
  strictEqual(gotVf.timestamp, 1234);
  gotVf.close();
  await vWriter.close();
  const vEnd = await vReader.read();
  strictEqual(vEnd.done, true);

  const aGen = new MediaStreamTrackGenerator({ kind: "audio" });
  const aProc = new MediaStreamTrackProcessor({ track: aGen });
  const aWriter = aGen.writable.getWriter();
  const aReader = aProc.readable.getReader();
  const adSamples = new Float32Array(256);
  adSamples.fill(0.5);
  await aWriter.write(new AudioData({
    format: "f32-planar",
    sampleRate: 48000,
    numberOfFrames: 256,
    numberOfChannels: 1,
    timestamp: 5000,
    data: adSamples,
  }));
  const aRead = await aReader.read();
  strictEqual(aRead.done, false);
  strictEqual(aRead.value instanceof AudioData, true);
  const gotAd = aRead.value as AudioData;
  strictEqual(gotAd.numberOfFrames, 256);
  strictEqual(gotAd.sampleRate, 48000);
  gotAd.close();
  await aWriter.close();
  const aEnd = await aReader.read();
  strictEqual(aEnd.done, true);

  console.log("media capture & recorder: ok");
}

await main();
