# The Web media APIs

WebCodecs, the media elements, capture and recording: the standards'
interfaces as TypeScript in `lib/@tsllvm/webcodecs/` over codecs in C in
`runtime/codec*.c`. The globals a page has are `lib/global/webcodecs/`, and
`tsllvm:webcodecs` is the same classes under a specifier. Each standard's IDL
is pinned under `runtime/vendor/w3c/`, and the gate's `media` group holds the
package to every member of the declarations it owns there, so how much is
built is a number and not a sentence.

## Held to Chrome, as Web Audio is

Node has none of these, so the reference is the page: every fixture under
`tests/media/` runs natively under `--rc-check` and in a headless Chrome
page through the same harness the `audio` group uses, and the two outputs
are compared line by line, numbers to a tolerance the fixture names. A
decoded sample is printed as the page prints it, so a decoder held exactly is
one whose fixture passes at a tolerance of nought.

What that decided is the same as it decided for Web Audio: the standard
leaves the numbers to the implementation, and a program sees Chrome's. Where
Chrome's answer comes from a library, this calls the same library built the
same way; where it comes from Chrome's own code, that code is ported.

## `AudioData` and the encoded chunks

An `AudioData` holds its samples in the format it was made with, and `copyTo`
is Chrome's three paths: a copy that keeps the sample type interleaves,
deinterleaves or copies, and one that changes it goes through a float bus,
`AudioBuffer::ReadFrames` then `FromFloat`. The integer formats are scaled by
one factor below zero and another above, `FixedSampleTypeTraits`, clipped at
the ends and truncated, every step in float: `s16` to `f32` is a multiply by
the float nearest `1/32767` above zero and `1/32768` below, and a NaN into an
integer format is what x86's cast to 32 bits answers, the integer indefinite
value, cut to the width, so `s32` holds its lowest value and `s16` and `u8`
hold zero. A duration is `frames * 1e6 / rate` truncated, which is
`CalculateDuration`. The transfer list detaches what it names.
`tests/media/audio_data.ts` holds every conversion and every refusal to the
page.

`EncodedAudioChunk` and `EncodedVideoChunk` are bytes, a type, a timestamp and
a duration clamped to what a `TimeDelta` holds.

## `AudioDecoder`

The control queue is Chrome's `DecoderTemplate`: a method validates and throws
where the program called it, and what it asks for is a request worked through
in a task of its own, so an output, an error and a settled flush reach the
program after the call that caused them. A configuration Chrome can parse and
has no decoder for is accepted at the call and closes the decoder from the
queue with `NotSupportedError`, the flush waiting behind it rejected with the
same error. `tests/media/audio_decoder.ts` holds the states, the queue size,
the messages and what a reset and a close do to a flush.

Each codec is the decoder a page decodes it with, in the sample format that
decoder answers:

- Opus through libopus, interleaved `f32`, the identification header's
  pre-skip taken off the front where the description carries one, and its
  channel mapping reordered as `OpusAudioDecoder` reorders it.
- AAC through `audio_aac.c`, planar `f32`: raw access units behind an
  `AudioSpecificConfig`, or ADTS frames with no description, and HE-AAC whose
  rate the decoder learns is twice the configuration's.
- MP3 and FLAC, which Chrome 152 decodes with Symphonia: interleaved `f32` a
  frame a chunk with nothing off the front for MP3 through dr_mp3, and
  interleaved `s32` with the frame's bits at the top for FLAC through
  dr_flac, a frame decoded behind the description.
- Vorbis through stb_vorbis's push API, each packet on an Ogg page of its own:
  nothing for the first packet and the overlap of each with the one before
  after that, planar `f32`, which is FFmpeg's decoder's answer.
- The PCM codecs as FFmpeg decodes them, interleaved: 24-bit widened into the
  top of 32 and labelled `s32`, and G.711 expanded to `s16`.

Every output is timed by a port of `AudioDiscardHelper`, which is where a page
gets its timestamps: the first chunk's timestamp, clamped at zero, is the base,
and each output is the base plus the frames before it, whatever the chunks
after the first said. A chunk that decoded to nothing still sets the base.

What the fixtures measure against the page: Opus exact, FLAC and PCM exact,
AAC LC within the sixth decimal, HE-AAC within 5e-5 (FFmpeg's C and x86
builds differ by 1.4e-5 on spectral band replication and a page runs the
second), MP3 and Vorbis within the seventh decimal on a sample, which a sum
over a frame's squares carries into the sixth.

## `AudioEncoder` over Opus

Opus is the one codec a page on Linux encodes; AAC's encoder is the
platform's on macOS and Windows, and FLAC, Vorbis and the rest parse and are
not supported, as there. The control queue is Chrome's `EncoderBase`: a
configuration's syntax is refused at the call, what the codec cannot take once
the request is worked, and an input whose rate or channels do not match the
configuration closes the encoder with `EncodingError`.

The encoder is Chrome's `AudioOpusEncoder` behind its `ConvertingAudioFifo`.
Input at a rate libopus does not take is resampled to 48 kHz by
`media::SincResampler` asking 512 frames at a time, which selects its 64-tap
kernel, primed with silence, and cut into packets of the frame duration. A
duration libopus has no packet for, 30 ms, is shorter packets joined by the
repacketizer. A flush pushes the encoder's lookahead in silence at the input's
rate and pads the last packet with zeros. Every packet is timed from the first
input after a configure or a flush by the frames before it, and the first
carries the identification header Chrome writes, whose rate field holds the
input's rate in its low sixteen bits.

The resampler is `runtime/sinc.c`, shared with `decodeAudioData`, which asks
64 frames at a time and so gets the 32-tap kernel: one streaming port of
Chromium's, the kernel chosen by the request size as Chromium chooses it.

### libopus as Chromium builds it

libopus used to be the float C build, and a page's decode differed from it in
the seventh decimal place, which was put down to the order of summation in
Chromium's x86 kernels. Built as `third_party/opus/BUILD.gn` builds it on x86,
with run-time CPU detection choosing among the SSE, SSE4.1 and AVX2 kernels,
`-ffp-contract=off` and `-fno-math-errno` on every file as Chromium's own
compiler configuration has them, a decode is the page's to the bit, and an
encode is the page's bytes: from 44.1 kHz at 32 kbps, at 48 and 16 kHz, in 10
and 30 ms packets, and in stereo, `tests/media/encode_opus.ts`.

Above complexity 4 a packet in a few comes out a byte longer or shorter than
the page's, at 48 kHz from complexity 5 and at 16 kHz at complexities 0 to 2
and from 5, on the same input. Capping the CPU level the kernels are chosen at
changes nothing here, so it is not the kernels, and it is not yet found. The
fixture holds the default complexity to its shape, the timestamps, durations
and description, and not its bytes.

## `VideoFrame` and `VideoColorSpace`

A `VideoFrame` is a handle on a frame, and the frame is `media::VideoFrame`'s
model in `lib/@tsllvm/webcodecs/video_frame.ts`: bytes, an offset and a stride
a plane, a coded size, a visible rectangle, a natural size, a colour space, a
duration and a turn. Nothing changes a frame once it is made. A `VideoFrame`
over another with a new rectangle, format or turn is a new frame over the
same bytes, which is `WrapVideoFrame`, `clone` is a second handle on the one
frame, and `close` lets go of the handle and keeps the timestamp and duration,
which a closed frame still reports.

A frame from bytes is made the way Blink makes one, and the edges show:

- The bytes are copied, and only the visible rectangle of them, into a frame
  whose coded size is that rectangle rounded up to the format's sampling, so
  a 5 by 3 I420 frame reports a 6 by 4 coded size and one with a visible
  rectangle reports that rectangle at the origin.
- A transferred buffer is wrapped where it is, coded size and rectangle as
  given. The transfer list is `TransferArrayBufferForSpan`'s: every buffer
  checked, then all detached.
- A rotation is floored, taken modulo a turn and snapped to the nearest
  quarter with a half going up, and a turn added to a mirrored frame turns
  the other way, `VideoTransformation`.
- The init's members are read in code point order before anything else is
  asked, which decides which of two bad members a page is told about, and the
  12-bit formats with alpha are no format at all, Chrome 152's enum not
  having them.
- A partial colour space stays partial: each member the page did not give is
  null on the frame.

`copyTo` without a format copies each plane's rows under the rectangle. With
an RGB format it is `ConvertAndCopyToRGB`, which in a page is the frame drawn
onto a canvas, and that is carried over step for step in
`runtime/video_frame.c` and `runtime/video_color.c`:

- libyuv converts the YUV formats into Skia's native order with the matrix
  `ToSkYUVColorSpace` picks, BT.601's limited range for a frame that names
  none, premultiplying where the format has alpha, and the 12-bit 4:2:2 and
  4:4:4 formats are shifted to eight bits first as Chrome shifts them. The RGB
  formats are premultiplied into the same order the way `SkConvertPixels`
  does it.
- The draw is `SkBlitter::ChooseSprite`'s: a copy where no conversion is due
  and the orders match, and otherwise the raster pipeline's highp stages,
  converting into the target's space premultiplied, clamping, and
  unpremultiplying as the blitter stores. An opaque source drawn into RGBA is
  divided by whatever its padding byte holds, as the page's is.
- The colour spaces are `CompatRGBColorSpace` and `ToSkColorSpace` of the
  frame's, snapped by `SkColorSpace::MakeRGB`, and skcms, vendored from the
  Skia Chrome 152 builds, computes the matrices and inverts the transfer
  functions. The stages' multiply-adds are fused where Skia's AVX2 build fuses
  them, and the approximate `pow` is Skia's to the bit.
- A rectangle aligned only for RGB starts at the corner rounded down to the
  format's sampling, luma included, because that is where `visible_data`
  points.

`tests/media/video_frame.ts` holds the model and every refusal to the page,
and `tests/media/video_frame_rgb.ts` holds every conversion to it byte for
byte: fifteen YUV formats at a width that takes libyuv's vector rows and their
remainder, eleven colour spaces into sRGB and Display P3, and the RGB formats'
premultiplied round trip.

A PQ or HLG frame copied to RGB is refused by name. A page draws one through
Skia's global tone map as well, `skhdr::Metadata::makeToneMapColorFilter`,
which is not carried over, and a copy without it would be the wrong pixels.

## Found in Chrome on the way

Chrome 152's renderer dies copying an `AudioData` a `pcm-s24` decoder made,
the samples labelled `s32` and held as 24-bit, so the page stops answering;
`tests/media/decode_pcm.ts` describes those outputs and does not read them.
Here they are the widened 32-bit samples the label says.

## What is left

`VideoDecoder`, `VideoEncoder` and `ImageDecoder`; a `VideoFrame` made from
an image or a canvas, and drawn into one; the tone map an HDR frame's RGB
copy needs; the media elements; capture; `MediaRecorder`; and the four media
nodes of Web Audio, which wait on an element and a stream. The coverage
check owns a declaration once all of it is built, so its list in
`crates/gate/src/groups/media.rs` is this section read the other way.
