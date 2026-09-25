use super::*;

members! {
    // The raw half of WebCodecs: what `lib/@tsllvm/webcodecs/` calls, one
    // line per helper `runtime/codec_*.c` exports. The surface a program sees
    // is the standard's, TypeScript over these.
    "tsllvm:webcodecs/raw" {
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
    }
}
