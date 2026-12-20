//! The Web media APIs, held to the page's own.
//!
//! Node has none of them, so every fixture under `tests/media/` is held to
//! Chrome the way a Web Audio fixture is: run here under `--rc-check` and as a
//! module in a headless Chrome page, and the two outputs compared line by
//! line, numbers to the tolerance a fixture names. A decoded frame is exact by
//! the codec's specification, so a fixture prints its bytes' digest and the
//! comparison is identity; a conversion to RGBA is libyuv's rounding.
//!
//! Each pinned standard has a coverage check shaped like Web Audio's, so how
//! much of it is built is a number this group holds: a declaration joins its
//! list once every member it declares is built.

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::program::Program;
use crate::sched::{Check, Outcome};

use super::audio::page_fixtures;
use super::canvas::{Standard, coverage};

pub const GROUP: &str = "media";

const WEBCODECS: Standard = Standard {
    path: "runtime/vendor/w3c/webcodecs.idl",
    also: &[
        "runtime/vendor/w3c/webcodecs-aac-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-av1-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-avc-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-flac-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-hevc-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-opus-codec-registration.idl",
        "runtime/vendor/w3c/webcodecs-vp9-codec-registration.idl",
    ],
    module: "ferrits:webcodecs",
    owned: WEBCODECS_OWNED,
    renamed: &[],
    scratch: "webcodecs-idl",
    done: "webcodecs idl: ok",
    realm: None,
};

/// The declarations of the pinned WebCodecs IDL the package answers for
/// whole, which is what is left read the other way.
const WEBCODECS_OWNED: &[&str] = &[
    "AacBitstreamFormat",
    "AacEncoderConfig",
    "AlphaOption",
    "AudioData",
    "AudioDataCopyToOptions",
    "AudioDataInit",
    "AudioDecoder",
    "AudioDecoderConfig",
    "AudioDecoderInit",
    "AudioDecoderSupport",
    "AudioEncoder",
    "AudioEncoderConfig",
    "AudioEncoderInit",
    "AudioEncoderSupport",
    "AudioSampleFormat",
    "AvcBitstreamFormat",
    "AvcEncoderConfig",
    "CodecState",
    "EncodedAudioChunk",
    "EncodedAudioChunkInit",
    "EncodedAudioChunkMetadata",
    "EncodedAudioChunkType",
    "EncodedVideoChunk",
    "EncodedVideoChunkInit",
    "EncodedVideoChunkMetadata",
    "EncodedVideoChunkType",
    "FlacEncoderConfig",
    "HardwareAcceleration",
    "HevcBitstreamFormat",
    "HevcEncoderConfig",
    "ImageDecodeOptions",
    "ImageDecoder",
    "ImageDecodeResult",
    "ImageDecoderInit",
    "ImageTrack",
    "ImageTrackList",
    "LatencyMode",
    "OpusApplication",
    "OpusBitstreamFormat",
    "OpusEncoderConfig",
    "OpusSignal",
    "PlaneLayout",
    "SvcOutputMetadata",
    "VideoColorPrimaries",
    "VideoColorSpace",
    "VideoColorSpaceInit",
    "VideoDecoder",
    "VideoDecoderConfig",
    "VideoDecoderInit",
    "VideoDecoderSupport",
    "VideoEncoder",
    "VideoEncoderBitrateMode",
    "VideoEncoderConfig",
    "VideoEncoderEncodeOptions",
    "VideoEncoderEncodeOptionsForAv1",
    "VideoEncoderEncodeOptionsForAvc",
    "VideoEncoderEncodeOptionsForHevc",
    "VideoEncoderEncodeOptionsForVp9",
    "VideoEncoderInit",
    "VideoEncoderSupport",
    "VideoFrame",
    "VideoFrameBufferInit",
    "VideoFrameCopyToOptions",
    "VideoFrameInit",
    "VideoFrameMetadata",
    "VideoMatrixCoefficients",
    "VideoPixelFormat",
    "VideoTransferCharacteristics",
];

const MEDIA_CAPTURE: &str = "tests/window/media_capture.ts";
const HARDWARE_APIS: &str = "tests/window/hardware.ts";

fn run_native_media(ctx: &Ctx, p: &Program) -> Outcome {
    let built = match build::build(ctx, p, &["--rc-check"]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 4))),
    };
    let spec = RunSpec { timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    let text = out.stdout_str();
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&text, 4)));
    }
    Outcome::Pass(text.lines().last().unwrap_or("").to_string())
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = page_fixtures(ctx, GROUP, "tests/media");
    out.push(Check::new(GROUP, "every member of the pinned WebCodecs IDL", |ctx| {
        coverage(ctx, &WEBCODECS)
    }));
    let cap = Program::load(&ctx.root, &ctx.root.join(MEDIA_CAPTURE));
    out.push(Check::new(GROUP, cap.name.clone(), move |ctx| run_native_media(ctx, &cap)));
    let hw = Program::load(&ctx.root, &ctx.root.join(HARDWARE_APIS));
    out.push(Check::new(GROUP, hw.name.clone(), move |ctx| run_native_media(ctx, &hw)));
    out
}
