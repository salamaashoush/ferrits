use super::*;

members! {
    // The raw half of WebCodecs: what `lib/@ferrits/webcodecs/` calls, one
    // line per helper `runtime/codec_*.c` exports. The surface a program sees
    // is the standard's, TypeScript over these.
    "ferrits:webcodecs/raw" {
        // An `AudioDecoder`'s codec: the codec's number, the config's rate
        // and channels, and its description or an empty array. Null where
        // the codec does not open with that config.
        fn audioDecoder(Num, Num, Num, (Prim<U8>)) -> (Null<MediaValue>) =
            Lower::Rt("ts_codec_audio_decoder", &[At(0), At(1), At(2), At(3)]);
        fn audioDecode(MediaValue, (Prim<U8>), Num) -> Num =
            Lower::Rt("ts_codec_audio_decode", &[At(0), At(1), At(2)]);
        fn audioReset(MediaValue) -> Void = Lower::Rt("ts_codec_audio_reset", &[At(0)]);
        fn audioNext(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_codec_audio_next", &[At(0), At(1)]);
        fn audioTake(MediaValue, (Prim<U8>)) -> Void = Lower::Rt("ts_codec_audio_take", &[At(0), At(1)]);
        // An `AudioEncoder`'s Opus, from the numbers its config comes to.
        fn opusEncoder((Prim<F64>)) -> (Null<MediaValue>) = Lower::Rt("ts_codec_opus_encoder", &[At(0)]);
        fn opusEncode(MediaValue, (Prim<F32>), Num, Num) -> Num =
            Lower::Rt("ts_codec_opus_encode", &[At(0), At(1), At(2), At(3)]);
        fn opusFlush(MediaValue) -> Num = Lower::Rt("ts_codec_opus_flush", &[At(0)]);
        fn opusDescription(MediaValue, (Prim<U8>)) -> Void =
            Lower::Rt("ts_codec_opus_description", &[At(0), At(1)]);
        fn encodedNext(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_codec_encoded_next", &[At(0), At(1)]);
        fn encodedTake(MediaValue, (Prim<U8>)) -> Void = Lower::Rt("ts_codec_encoded_take", &[At(0), At(1)]);
        // A plane's rows from one buffer into another: source, its offset
        // and stride, destination, its offset and stride, bytes a row, rows.
        fn copyPlane((Prim<U8>), Num, Num, (Prim<U8>), Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_video_copy_plane", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
        // A frame's rectangle into an RGB layout, the numbers being what
        // `convertParams` in `video_frame.ts` lays out.
        fn frameToRGB((Prim<U8>), (Prim<F64>), (Prim<U8>)) -> Void =
            Lower::Rt("ts_video_to_rgb", &[At(0), At(1), At(2)]);
        // A `VideoDecoder`'s codec: the codec's number, the coded size the
        // configuration hints at, and whether it asked for low latency. Null
        // where the codec does not open.
        fn videoDecoder(Num, Num, Num, Num) -> (Null<MediaValue>) =
            Lower::Rt("ts_codec_video_decoder", &[At(0), At(1), At(2), At(3)]);
        fn videoDecode(MediaValue, (Prim<U8>), Num) -> Num = Lower::Rt("ts_codec_video_decode", &[At(0), At(1), At(2)]);
        fn videoFlush(MediaValue, Num, Num, Num) -> Num =
            Lower::Rt("ts_codec_video_flush", &[At(0), At(1), At(2), At(3)]);
        fn videoReset(MediaValue) -> Void = Lower::Rt("ts_codec_video_reset", &[At(0)]);
        fn videoNext(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_codec_video_next", &[At(0), At(1)]);
        fn videoTake(MediaValue) -> (Prim<U8>) = Lower::Rt("ts_codec_video_take", &[At(0)]);
        fn videoKeyFrame(Num, (Prim<U8>)) -> Num = Lower::Rt("ts_codec_video_key_frame", &[At(0), At(1)]);
        fn videoSupported(Num, Num) -> Num = Lower::Rt("ts_codec_video_supported", &[At(0), At(1)]);
        // A frame converted and scaled into an encoder's planes, by the
        // parameters `inputOf` in `video_encoder.ts` lays out.
        fn convertScale((Prim<U8>), (Prim<F64>), (Prim<U8>)) -> Num =
            Lower::Rt("ts_video_convert_scale", &[At(0), At(1), At(2)]);
        fn videoEncoder((Prim<F64>)) -> (Null<MediaValue>) = Lower::Rt("ts_codec_venc_open", &[At(0)]);
        fn videoEncoderChange(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_codec_venc_change", &[At(0), At(1)]);
        fn videoEncode(MediaValue, (Prim<U8>), (Prim<F64>)) -> Num =
            Lower::Rt("ts_codec_venc_encode", &[At(0), At(1), At(2)]);
        fn videoEncodedNext(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_codec_venc_next", &[At(0), At(1)]);
        fn videoEncodedTake(MediaValue, (Prim<U8>), (Prim<U8>)) -> Void =
            Lower::Rt("ts_codec_venc_take", &[At(0), At(1), At(2)]);
        // An `ImageDecoder`'s decoder: the MIME type's number, whether colour
        // spaces are ignored, the animation option, and the desired size or
        // 0 by 0. Null for a type with no decoder.
        fn imageDecoder(Num, Num, Num, Num, Num) -> (Null<MediaValue>) =
            Lower::Rt("ts_image_decoder", &[At(0), At(1), At(2), At(3), At(4)]);
        fn imageAppend(MediaValue, (Prim<U8>), Num) -> Void = Lower::Rt("ts_image_append", &[At(0), At(1), At(2)]);
        fn imageMetadata(MediaValue, (Prim<F64>)) -> Num = Lower::Rt("ts_image_metadata", &[At(0), At(1)]);
        fn imageDecode(MediaValue, Num, Num, (Prim<F64>)) -> Num =
            Lower::Rt("ts_image_decode", &[At(0), At(1), At(2), At(3)]);
        fn imageTake(MediaValue) -> (Prim<U8>) = Lower::Rt("ts_image_take", &[At(0)]);
        fn imageReinitialize(MediaValue, Num) -> Void = Lower::Rt("ts_image_reinitialize", &[At(0), At(1)]);
        fn imageClear(MediaValue) -> Void = Lower::Rt("ts_image_clear", &[At(0)]);
    }
}
