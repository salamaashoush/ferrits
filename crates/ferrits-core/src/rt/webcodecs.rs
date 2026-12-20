use super::{Flag, Rt, rt};

/// WebCodecs' helpers: `runtime/media.c` and `runtime/codec_*.c`.
///
/// Every `ptr` that is not an array is a `TsMediaValue`, one counted handle
/// for whatever a codec unit holds, freed through the function that unit
/// left in it.
pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_media_dup", "void", &["ptr"], Flag::NONE),
    rt("ts_media_drop", "void", &["ptr"], Flag::NONE),
    // `codec_audio.c`: an `AudioDecoder`'s codec.
    rt("ts_codec_audio_decoder", "ptr", &["double", "double", "double", "ptr"], Flag::NONE),
    rt("ts_codec_audio_decode", "double", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_codec_audio_reset", "void", &["ptr"], Flag::NONE),
    rt("ts_codec_audio_next", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_audio_take", "void", &["ptr", "ptr"], Flag::NONE),
    // `codec_audio_encode.c`: an `AudioEncoder`'s Opus.
    rt("ts_codec_opus_encoder", "ptr", &["ptr"], Flag::NONE),
    rt("ts_codec_opus_encode", "double", &["ptr", "ptr", "double", "double"], Flag::NONE),
    rt("ts_codec_opus_flush", "double", &["ptr"], Flag::NONE),
    rt("ts_codec_opus_description", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_encoded_next", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_encoded_take", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_video_copy_plane", "void", &["ptr", "double", "double", "ptr", "double", "double", "double", "double"], Flag::NONE),
    rt("ts_video_to_rgb", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_codec_video_decoder", "ptr", &["double", "double", "double", "double"], Flag::NONE),
    rt("ts_codec_video_decode", "double", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_codec_video_flush", "double", &["ptr", "double", "double", "double"], Flag::NONE),
    rt("ts_codec_video_reset", "void", &["ptr"], Flag::NONE),
    rt("ts_codec_video_next", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_video_take", "ptr", &["ptr"], Flag::NONE),
    rt("ts_codec_video_key_frame", "double", &["double", "ptr"], Flag::NONE),
    rt("ts_codec_video_supported", "double", &["double", "double"], Flag::NONE),
    rt("ts_video_convert_scale", "double", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_codec_venc_open", "ptr", &["ptr"], Flag::NONE),
    rt("ts_codec_venc_change", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_venc_encode", "double", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_codec_venc_next", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_codec_venc_take", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    // `image_decode.c`: an `ImageDecoder`'s decoder.
    rt("ts_image_decoder", "ptr", &["double", "double", "double", "double", "double"], Flag::NONE),
    rt("ts_image_append", "void", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_image_metadata", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_image_decode", "double", &["ptr", "double", "double", "ptr"], Flag::NONE),
    rt("ts_image_take", "ptr", &["ptr"], Flag::NONE),
    rt("ts_image_reinitialize", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_image_clear", "void", &["ptr"], Flag::NONE),
];
