// WebCodecs, the standard's interfaces as TypeScript over codecs in C in
// `runtime/codec*.c`. The globals a page has are `lib/global/webcodecs/`, and
// `ferrits:webcodecs` is the same classes under a specifier. The pinned IDL is
// `runtime/vendor/w3c/webcodecs.idl`.

export type { AllowSharedBufferSource } from "./buffers.ts";
export { AudioData } from "./audio_data.ts";
export type { AudioDataCopyToOptions, AudioDataInit, AudioSampleFormat } from "./audio_data.ts";
export { AudioDecoder } from "./audio_decoder.ts";
export type { AudioDecoderConfig, AudioDecoderInit, AudioDecoderSupport } from "./audio_decoder.ts";
export { AudioEncoder } from "./audio_encoder.ts";
export type {
  AacBitstreamFormat,
  AacEncoderConfig,
  AudioEncoderConfig,
  AudioEncoderInit,
  AudioEncoderSupport,
  BitrateMode,
  EncodedAudioChunkMetadata,
  FlacEncoderConfig,
  OpusApplication,
  OpusBitstreamFormat,
  OpusEncoderConfig,
  OpusSignal,
} from "./audio_encoder.ts";
export type { CodecState, WebCodecsErrorCallback } from "./codec.ts";
export { EncodedAudioChunk, EncodedVideoChunk } from "./chunk.ts";
export type {
  EncodedAudioChunkInit,
  EncodedAudioChunkType,
  EncodedVideoChunkInit,
  EncodedVideoChunkType,
} from "./chunk.ts";
export { ImageDecoder, ImageTrack, ImageTrackList } from "./image_decoder.ts";
export type { ImageBufferSource, ImageDecodeOptions, ImageDecodeResult, ImageDecoderInit } from "./image_decoder.ts";
export { VideoColorSpace } from "./color_space.ts";
export type {
  VideoColorPrimaries,
  VideoColorSpaceInit,
  VideoMatrixCoefficients,
  VideoTransferCharacteristics,
} from "./color_space.ts";
export { VideoFrame } from "./video_frame.ts";
export type {
  AlphaOption,
  PlaneLayout,
  PredefinedColorSpace,
  VideoFrameBufferInit,
  VideoFrameCopyToOptions,
  VideoFrameInit,
  VideoFrameMetadata,
  VideoPixelFormat,
} from "./video_frame.ts";
export { VideoDecoder } from "./video_decoder.ts";
export type {
  HardwareAcceleration,
  VideoDecoderConfig,
  VideoDecoderInit,
  VideoDecoderSupport,
  VideoFrameOutputCallback,
} from "./video_decoder.ts";
export { VideoEncoder } from "./video_encoder.ts";
export type {
  AvcBitstreamFormat,
  AvcEncoderConfig,
  EncodedVideoChunkMetadata,
  EncodedVideoChunkOutputCallback,
  HevcBitstreamFormat,
  HevcEncoderConfig,
  LatencyMode,
  SvcOutputMetadata,
  VideoEncoderBitrateMode,
  VideoEncoderConfig,
  VideoEncoderEncodeOptions,
  VideoEncoderEncodeOptionsForAv1,
  VideoEncoderEncodeOptionsForAvc,
  VideoEncoderEncodeOptionsForHevc,
  VideoEncoderEncodeOptionsForVp9,
  VideoEncoderInit,
  VideoEncoderSupport,
} from "./video_encoder.ts";
