// WebCodecs as globals, which is how a page has it.
//
// The standard puts every interface on the global object and gives no module
// to import them from. This file is a dependency of a program only where one
// of these names is unresolved in it, so a program that never writes
// `AudioData` links none of it. `tsllvm:webcodecs` is the same surface under
// a specifier, one implementation spelt twice.

export {
  AudioData, AudioDecoder, AudioEncoder, EncodedAudioChunk, EncodedVideoChunk, VideoColorSpace, VideoDecoder, VideoFrame,
} from "tsllvm:webcodecs";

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
  AllowSharedBufferSource,
  AudioDataCopyToOptions,
  AudioDataInit,
  AudioDecoderConfig,
  AudioDecoderInit,
  AudioDecoderSupport,
  CodecState,
  AudioSampleFormat,
  EncodedAudioChunkInit,
  EncodedAudioChunkType,
  EncodedVideoChunkInit,
  EncodedVideoChunkType,
  WebCodecsErrorCallback,
  AlphaOption,
  PlaneLayout,
  PredefinedColorSpace,
  HardwareAcceleration,
  VideoDecoderConfig,
  VideoDecoderInit,
  VideoDecoderSupport,
  VideoFrameOutputCallback,
  VideoColorPrimaries,
  VideoColorSpaceInit,
  VideoFrameBufferInit,
  VideoFrameCopyToOptions,
  VideoFrameInit,
  VideoFrameMetadata,
  VideoMatrixCoefficients,
  VideoPixelFormat,
  VideoTransferCharacteristics,
} from "tsllvm:webcodecs";
