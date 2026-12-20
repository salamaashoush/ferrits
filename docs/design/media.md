# The Web media APIs

WebCodecs, the media elements, capture and recording: the standards'
interfaces as TypeScript in `lib/@ferrits/webcodecs/` over codecs in C in
`runtime/codec*.c`. The globals a page has are `lib/global/webcodecs/`, and
`ferrits:webcodecs` is the same classes under a specifier. Each standard's IDL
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

Which Chrome is the current Stable release as Google builds it: `just
chrome` fetches it from Chrome for Testing into `~/.cache/ferrits-chrome`,
and the gate's header names the version it asks. A distribution's package on
the path is the wrong answer twice over, lagging the release by weeks and,
for Arch's Chromium, linking the system's libopus and OpenH264 rather than
the copies Chrome ships. The page runs with `--disable-field-trial-config`,
because Chrome for Testing otherwise applies Chromium's field trial testing
configuration: under it 154 decodes Vorbis with Symphonia, which the release
ships off, and a Stable page on a fresh profile has no variations seed and
runs the code's own defaults. `FERRITS_CHROME` names another binary where a
question wants one.

## Reading a dictionary

A dictionary is read the way Chrome's bindings read it, before the interface
looks at a single member: `[EnforceRange]` truncates and refuses NaN, the
infinities and anything outside the type in three different sentences, an
enum refuses a string it does not list, and a dictionary inside another is
refused under both names, the outer member first. `lib/@ferrits/webcodecs/idl.ts`
is the one place those sentences are written, so `AudioData`, `VideoFrame`,
the four codec configurations and `VideoColorSpace` cannot word one refusal
two ways. What a configuration keeps is the truncated copy, and the copy
`isConfigSupported` answers lists its members in code point order with the
defaults Chrome's IDL declares, which is the order `JSON.stringify` shows a
page. `tests/media/webidl_dictionaries.ts` holds every refusal and every copy
to Chrome.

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

The queue is `lib/@ferrits/webcodecs/decoder.ts`, one generic class the audio
and the video decoder both extend, the codec behind it being what each fills
in. A flush sends the end of the stream and then opens the codec afresh with
the configuration it had, which is what `OnFlushDone` does, so what is
decoded after a flush starts over: Opus takes its pre-skip off the front
again and the timestamps start from the next chunk's,
`tests/media/decode_opus.ts`.

Each codec is the decoder a page decodes it with, in the sample format that
decoder answers:

- Opus through libopus, interleaved `f32`, the identification header's
  pre-skip taken off the front where the description carries one, and its
  channel mapping reordered as `OpusAudioDecoder` reorders it. A page decodes
  Opus with FFmpeg's own decoder rather than libopus, Chrome 152 leaving
  `kDirectOpusAudioDecoding` off, and the two round a few samples a frame a
  unit in the last place apart.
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

What the fixtures measure against the page: Opus within the eighth decimal,
FLAC and PCM exact,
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
compiler configuration has them, an encode is the page's bytes: from 44.1 kHz at 32 kbps, at 48 and 16 kHz, in 10
and 30 ms packets, in stereo and at the default complexity,
`tests/media/encode_opus.ts`. An encoder is not normative the way a decoder
is, and Arch's Chromium, which links the system's libopus 1.6.1, writes a
packet in a few a byte longer or shorter; against Google's builds every
packet at every complexity is the same bytes.

## `VideoFrame` and `VideoColorSpace`

A `VideoFrame` is a handle on a frame, and the frame is `media::VideoFrame`'s
model in `lib/@ferrits/webcodecs/video_frame.ts`: bytes, an offset and a stride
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

## A `VideoFrame` and a canvas

Both ways go through Chrome's software path, which is what a headless page
takes, and both are the page's bytes, `tests/media/video_frame_canvas.ts`.

**A frame from an `OffscreenCanvas` or an `ImageBitmap`** holds the pixels
as the image draws them, read back as premultiplied BGRA whatever the frame
calls itself: `VideoFrame::Create` keeps the historical premultiplied
`SkImage`, and the frame is labelled `BGRA`, or `BGRX` under
`alpha: "discard"`, in sRGB with the full range. A `copyTo` into RGBA then
reads those bytes as the unpremultiplied BGRA the label says, which is
where a page's `26` for a `25` comes from, and this does the same because it
is the same conversion. The timestamp is required, and the rest of the
`VideoFrameInit` reads the way it does over another frame.

**A frame drawn into a canvas or made into an `ImageBitmap`** is the picture
`CreateImageFromVideoFrame` makes: the visible rectangle as `copyTo` writes
it in RGBA, turned clockwise by the rotation and then mirrored, and scaled
to the display size with the bilinear filter a canvas draws at by default.
The scaling is Skia's raster pipeline, the one a page's is, rather than the
device's, so a frame shown at another size than it is coded at is the
page's pixels too, and its display size is what `drawImage`'s source
rectangle is measured in. What is drawn after that is the canvas's own
`drawImage`, which is Graphite on the device and does not claim the page's
pixels when it scales or blends; a frame drawn at its own size over nothing
is them.

The canvas names a frame by what it can do, `CanvasVideoFrame`, three
methods a `VideoFrame` has, so drawing on a canvas does not make every canvas
program compile the codecs; the codecs import the canvas for the images a
frame is made from. `OffscreenCanvas`, `ImageBitmap`, `ImageData`, `Path2D`
and `createImageBitmap` are globals as a page has them, `lib/global/canvas/`,
and `ferrits:canvas` is the same objects under a specifier. A fixture that
draws needs Dawn and the Skia shim and is skipped without them, in the words
the canvas group uses.

## `VideoDecoder`

The same queue with Chrome's video decoders behind it: libvpx for VP8 and VP9
and dav1d for AV1, both with Chrome's kernels, which change how fast a frame
decodes and not its bytes, a decoder being exact by its specification. Each is opened with the settings `VpxVideoDecoder` and
`Dav1dVideoDecoder` open it with: libvpx's thread count from the coded width
the configuration hints at and VP9's loop filter option, dav1d's from its
height, one frame of delay where the program asked for low latency, and no
spatial layer but the highest. `runtime/codec_video.c` is the decoder half.

What a page sees of a decoded frame is Chrome's wrapping of it, and each
decoder wraps differently:

- VP9's frame is wrapped where libvpx decoded it, so its coded width is
  libvpx's row stride, borders and alignment included: 128 for a 64 pixel
  frame. The copy out keeps those rows.
- VP8's is copied into a frame of its visible size rounded up to the
  sampling.
- AV1's coded size is its visible size, and a monochrome picture gets chroma
  planes at the middle value.
- A frame's colour space is the configuration's where that is a whole one,
  and the codec string's is REC709 unless it says otherwise, so libvpx's
  frames almost always carry it; dav1d's take the sequence header's where
  that is a whole one and the configuration's otherwise.
- The display size is the visible size grown to a display aspect the
  configuration gives, and the configuration's rotation and flip are the
  frame's.
- A chunk's duration reaches the frame with its timestamp, every timestamp up
  to it being dropped from the lookup, as `MakeOutput` does it over a map
  ordered by timestamp; B-frames come out in another order than they went
  in, and dropping in decode order lost the durations of the frames after
  them.

dav1d reads a chunk from its frame threads after `dav1d_send_data` returns,
so the chunk is copied into dav1d's own buffer rather than wrapped; wrapping
it decoded the first frames and failed the rest once the program's chunk was
freed.

The codec strings are `ParseVideoCodecString` ported: `vp8`, the long VP9
form, the AV1 form with its fixed widths, AVC and HEVC, with `vp9` and a bare
`avc1` refused as ambiguous. What `isConfigSupported` answers comes from the
codec string's colour space and not the configuration's, as it does in a
page. A key frame is checked where `decode` is called, with libvpx's
`vpx_codec_peek_stream_info` and, for AV1, the one question libgav1 is asked
there, a sequence header and a key frame header in the chunk.

`tests/media/decode_vpx.ts` and `tests/media/decode_av1.ts` hold every
decoded frame to the page byte for byte, as `copyTo` lays it out and
converted to RGBA, and `tests/media/video_decoder.ts` holds the support
answers, the refusals and the messages.

H.264 is decoded by the machine's own decoder through VA-API, never by a
decoder of this project's, which is the decision the brief made. A page
without a hardware decoder, which is every headless page the gate asks,
decodes it with FFmpeg's software decoder instead, and H.264 decoding is
exact by its specification, so the pixels are the same either way; what
differs is everything around them, and that is laid out as FFmpeg's frames
are. Chrome's hardware path is ported to drive the hardware:
`runtime/h264_parse.c` is `H264Parser` as far as a hardware decoder is
handed its syntax, `runtime/h264_decode.c` is `H264Decoder` and `H264DPB`,
the picture order counts, reference lists and their reordering, marking,
frame number gaps and bumping, and `runtime/vaapi.c` is
`H264VaapiVideoDecoderDelegate` with the calls of `VaapiWrapper` it needs.
libva is opened at run time, so a machine without it answers that H.264 has
no decoder rather than failing to start.

There is one display for the process, opened on first use and kept, as
Chrome's `VADisplayStateSingleton` is, and every call on it holds one lock.
Initialising a driver is the expensive part of VA-API, a CUDA context on
NVIDIA's, and opening a display for the support question and another for the
decoder more than doubled what a short stream cost. A picture is copied
once, out of the surface into the frame's own block, and nothing after that
copies it: `videoTake` hands the block to the program as an `ArrayBuffer`
over external storage, and `ArrayBuffer.prototype.transfer` to the same
length and shape now takes the block as it is, the way V8 does, so the
frame built over the transferred bytes costs nothing either. Decoding 150
frames of 720p with B-frames, closing each frame costs 0.87 times the cycles
of a C loop over the same port that copies each picture out once, and a
`copyTo` of every frame, a second copy the C loop does not make, brings it
to 1.1 times.

What a page sees of an FFmpeg frame, and so of one here:

- The coded size is FFmpeg's `avcodec_align_dimensions2` for H.264: the
  width to 16 and at least 32, the height to 32 and two rows more, so a
  320 by 240 stream's frames are 320 by 258.
- The visible rectangle starts at the origin, where FFmpeg's cropping moves
  the picture, and the pixel aspect in the SPS's VUI widens or heightens the
  display size where the configuration gives no display aspect.
- The colour space is the VUI's where it names any member, with a range that
  is full unless it says limited, which is Chrome's reading of FFmpeg's
  frame; a GBR matrix on 4:2:0 is taken for BT.709; a stream naming none
  gets the configuration's.

In front of the decoder is what blink puts there: an avcC read as
`AVCDecoderConfigurationRecord` reads it, refused with "Failed to parse
avcC.", and each chunk of an AVC stream turned into Annex B with the
parameter sets before the first chunk after a configure or a flush, by
`H264ToAnnexBBitstreamConverter`, `lib/@ferrits/webcodecs/avc.ts`. A key
frame is `AVC::AnalyzeAnnexB`'s: an IDR with an SPS and a PPS before it, or
a recovery point that recovers at once.

Two divergences follow from the decision, and both are the machine's answer
rather than an approximation. A page's FFmpeg decodes the high 10, 4:2:2 and
4:4:4 profiles, which no VA-API driver Chrome drives does, so here those are
unsupported; and a stream smaller than the hardware's minimum, 64 by 48 on
this machine's AMD and NVIDIA decoders alike, fails to decode where a page
falls back to software.

`tests/media/decode_h264.ts` holds four streams to Chrome 154 byte for byte,
in the AVC format and as Annex B: baseline, main with a pyramid of B-frames,
high with an 8x8 transform, a custom quantizer matrix, weighted prediction
and two slices, and a cropped one with a VUI colour space and pixel aspect.
They decode identically on this machine's AMD and NVIDIA decoders, and its
`// hardware: vaapi` line makes the gate skip it where there is no libva or
no render node.

HEVC is unsupported in a headless page as it is here.

## `VideoEncoder` over libvpx, libaom and OpenH264

VP8 and VP9 are libvpx's, configured the way `VpxVideoEncoder` configures
it. One pass with no lag, so an encode's packet is out before `encode`
returns and a flush has nothing to push. Real time at speed 7 for VP9 and -6
for VP8. The quantizer between 2 and 58, 12 at the bottom for VP8 screen
content. A bitrate of two megabits for 720p at 30 frames, scaled by the area
and the rate where the program names none. Threads by the frame's area, up to
the cores there are. VP9's tile columns by its width, row threading, and
cyclic refresh under a constant bitrate. Temporal layers for `L1T2` and
`L1T3`. In quantizer mode, the whole 0 to 63 range, with each frame's
quantizer taken as the byte Chrome's signature makes of it. Nothing is ever
dropped, the threshold that would drop being behind a feature Chrome ships
off. `runtime/codec_video_encode.c` is that half.

AV1 is libaom's encoder under `Av1VideoEncoder`'s configuration, which is the
same shape with its own numbers. Real time only, the one usage Chrome builds
libaom for, at speed 9 under a real-time latency mode and 7 otherwise. The
quantizer between 10 and 56, or 1 to 63 in quantizer mode. Tiles from the
thread count rather than the width: 2 by 2 for four threads, 4 by 2 for
eight, 4 by 4 for sixteen. Order hints, OBMC, warped and global motion,
reference motion vectors, and four of the intra tools off; palettes on for
screen content only. libaom is told the time as a sum of frame durations in
milliseconds, never the program's timestamps, so an irregular clock does not
steer its rate control. Eight bits only, as Chrome builds it: the main profile
takes 4:2:0, the high profile 4:4:4, and the professional profile is refused
as Chrome refuses it. A scalability mode of `manual` gives libaom a reference
configuration that refreshes and refers to nothing, which is what a page asks
for when it cannot name a buffer.

H.264 is OpenH264 under `OpenH264VideoEncoder`'s configuration: real time at
medium complexity, a thread and a slice for each thread the frame's area
earns, rate control only where a bitrate was given and none otherwise, and
temporal layers, with screen content falling back to camera content past two
layers, where OpenH264 asserts. It encodes baseline, main, extended and high,
after the codec string's constraint flags have lowered the profile the way
Chrome's parser lowers it, and refuses the rest by name. A frame larger than
the configured size and of the same shape reaches OpenH264 as it is, and
OpenH264 scales it down itself; any other frame is converted to I420 at the
configured size first. A frame whose colour space is a whole one has it
written into the stream, which takes initialising OpenH264 again, as Chrome
does. Unless the configuration asks for Annex B, the stream goes through a
port of `H264AnnexBToAvcBitstreamConverter`, `runtime/h264_avc.c`: units
prefixed by their lengths, the parameter sets taken out, and an
`AVCDecoderConfigurationRecord` for the chunk's metadata whenever they change.
OpenH264's warnings go nowhere, as a page's renderer keeps them out of sight.

A frame reaches libvpx as `VpxVideoEncoder::Encode` hands it over. One of
another size, format or chroma stride is converted first by
`VideoFrameConverter`'s rules as Chrome 153 rewrote them, ported in
`runtime/video_convert.c`. A change of size takes libyuv's box filter, and a
change of sampling alone takes no filter. NV12 is split and I422 resampled.
Ten and twelve bits are scaled at sixteen and either kept at ten or brought
down to eight, and eight bits are widened to ten for the ten bit profiles. An RGB frame
keeps its primaries, transfer and range and is converted under the YUV
matrix they imply, BT.2020 for PQ, HLG or BT.2020 primaries, BT.601 for the
SMPTE 170M and BT.470 ones and BT.709 otherwise, so an sRGB frame is BT.709
full range; one whose colour space is not a whole one is BT.709 limited. A
frame with alpha is encoded without it.

The colour space is the frame's after that conversion. A change of it forces a key frame and is told to VP9, and the image
libvpx is handed keeps the last one told until a change of format or size
remakes it, which is Chrome's `vpx_image_` outliving a frame. The decoder
configuration a chunk carries is emitted on the first output and again
whenever what it would say changed: the codec string, the size, the display
aspect, the frame's turn and the colour space, BT.601 where the frame's is
not a whole one.

The control queue is Chrome's `EncoderBase` with its `VideoEncoder`: a
request is worked the moment nothing blocks, so an `encode` after the
configuration took reaches libvpx inside the call; a configure, a flush and a
sixth encode in flight block, and each finishes in a task of its own, the way
Chrome's offloaded encoder reports back. A second configure with the same
codec, profile and level changes the encoder's options in place, and VP9
refuses to grow past the size it was opened at, which configures it afresh.
Every frame after the first must share its turn, or `encode` throws
`DataError`. The dictionary is read the way Web IDL reads it before any of
that, `[EnforceRange]` and the enums in code point order, and the copy
`isConfigSupported` answers has Chrome's five defaults, `contentHint` among
them, whose empty string Chrome's IDL declares and the standard's does not.
HEVC's main, main 10 and range extension profiles pass the checks and have
no encoder, which is Chrome's answer too.

`tests/media/encode_vpx.ts` holds every chunk to the page's bytes across
the sizes, formats, profiles, layers, modes and colour changes, and
`tests/media/video_encoder.ts` the support answers, the refusals, the
messages and the queue. Chrome 152 converted RGB to BT.601 whatever the
frame said and could not convert I422 at all; 153 and 154 give the same
bytes as each other for every one of these.

What the encoder costs over libvpx itself is measured against a C loop
calling the same vendored libvpx with the same configuration, 150 frames at
640 by 480 with identical output: 1.026 times the C loop's cycles for VP8 and
1.021 for VP9, the difference being mostly the program generating its
frames. The metadata and parameter arrays and a converted frame's memory are
kept on the encoder and reused, as Chrome's frame pool reuses them, and libvpx
has Chrome's kernels, which the next section is.

`tests/media/encode_av1.ts` holds AV1 to the page the same way, the tiled
sizes and a second configure among it. Against a C loop over the same
vendored libaom, 150 frames at 640 by 480 with identical output, the
encoder's own path costs 1.0008 times the C loop's instructions once the
frames are made; making them is the rest of the difference.

`tests/media/encode_h264.ts` holds H.264 the same way, descriptions included.
Where a frame is large enough for two threads its bytes are not held: the two
slices are balanced by how long each took, which Chrome leaves on, and a page
gives different bytes from one run to the next as well. At 320 by 240 on one
thread the encoder's own path is 1.005 times a C loop's instructions over the
same OpenH264 and 1.012 times its cycles, with identical output.

## The codecs as Chrome builds them

Each codec library is the revision Chrome's `DEPS` pins for the Stable
release the gate asks, built with the configuration Chromium's own `BUILD.gn`
gives it on each platform, kernels included. A kernel is a file of intrinsics
or assembly for one instruction set, compiled for that set alone and reached
only through the pointer the library's run-time dispatch chose for the CPU a
program starts on, so a binary built here runs on any machine of its
architecture and uses what that machine has.

- libvpx is Chromium's `x64` configuration on x86-64, its MMX to AVX2
  intrinsics and forty-four files of nasm assembly, and its `arm64-highbd`
  one on arm64 Linux and macOS alike, NEON with the dotprod, i8mm, SVE and
  SVE2 kernels beside it. WebAssembly takes the generic configuration, which
  is C alone, as Chromium has no kernels for it either. `runtime/vendor/libvpx/
  config/` holds the three.
- libyuv builds its NEON rows with dotprod and i8mm, its SVE rows on every
  arm64 target, and its SME ones on arm64 Linux, which are where Chromium's
  `libyuv.gni` turns each on. The SME rows call compiler-rt's SME support
  routines, which Chrome's clang links and zig's runtime and libgcc before
  14 do not have. `runtime/vendor/compiler-rt` carries them at the revision
  Chrome 154's clang is, and they read whether the machine has SME from a
  word `runtime/sme.c` fills from the kernel's hardware capabilities, not
  from compiler-rt's own, which a toolchain may define already. A
  rotation under qemu as a CPU with SME takes the SME transpose and gives
  the NEON one's bytes.
- dav1d is Chromium's configuration for each of `linux/x64`,
  `linux/arm64` and `apple/arm64`, forty-six files of nasm assembly on
  x86-64 and nineteen of GNU assembly on arm64, which clang reads, and its
  no-assembly one for WebAssembly.
- libaom is Chromium's encoder-only build, real time and eight bits, its
  `x64` configuration with the SSE2 to AVX2 intrinsics and fourteen files of
  nasm assembly on x86-64, and `arm64-cpu-detect` with NEON, CRC32, dotprod,
  i8mm, SVE and SVE2 on arm64 Linux and macOS alike. It is the one library
  here whose arm64 answer depends on `-ffp-contract=off`, which Chromium
  passes to everything: its rate control is in doubles, and a fused multiply
  and add would choose other quantizers than the page does.
- OpenH264 is Chromium's encoder build, its C++ with twenty-one files of
  nasm assembly on x86-64 and the C++ alone on arm64, where Chromium builds
  none of the assembly either. The arm64 build gives Chrome's x86-64 bytes
  under qemu as a Cortex-A72 and as a CPU with SVE2.
- libopus keeps its x86 kernels, chosen at run time, and on arm64 takes its
  NEON ones, presumed present as Chromium presumes them.

nasm is the assembler libvpx's and dav1d's x86 assembly is written for, and neither clang nor
GNU as reads its syntax. Chromium builds its own from source as a host tool,
and so does this compiler: `runtime/vendor/nasm` is nasm at the revision
Chromium pins, built once per set of sources with the machine's clang into
the cache the first time a build needs it, `crates/ferrits/src/runtime/nasm.rs`.
It runs from the runtime's root by each unit's name, which is the path its
object records, so an object is the same bytes whichever extraction of the
runtime assembled it.

Kernels are not bitcode. Nothing calls one but a dispatch pointer, so the link
has nothing to inline, and the link's code generator assembles inline
assembly under the module's features rather than the function's, which
libyuv's i8mm rows do not survive.

libvpx's kernels are bit exact to its C, so the bytes are the same with them
as without: `tests/media/encode_vpx.ts` is Chrome 154's bytes on x86-64, and
an aarch64 build run under qemu as a Cortex-A72, a Neoverse N1 and a CPU with
SVE2 and i8mm writes the same bytes on all three. They agree with x86-64 in
every case but the frame scaled on its way in, where libyuv's NEON box filter
rounds otherwise than its x86 one; a page on arm64 runs the same NEON, and the
gate on an arm64 Mac, holding pages to the mac-arm64 Chrome for Testing, is
where that is checked. `tests/media/encode_av1.ts` is the same story: Chrome
154's bytes on x86-64, and on all three emulated CPUs the same bytes as each
other and as x86-64 but for that one scaled frame.

Decoding is exact either way, and the aarch64 build's VP8, VP9 and AV1
decodes, RGBA copies included, are Chrome 154's bytes under qemu as a
Cortex-A72 and as a CPU with SVE2.

What they are worth, measured with identical output. Encoding 150 frames at
640 by 480, as the encoder above measures it: VP8 went from 4.05 to 1.15
billion cycles, 3.5 times, and VP9 from 7.86 to 2.44, 3.2 times. Decoding
four seconds of 720p AV1 on one thread went from 2.61 to 0.59 billion
cycles, 4.4 times.

## Found in Chrome on the way

Chrome 152's renderer dies copying an `AudioData` a `pcm-s24` decoder made,
the samples labelled `s32` and held as 24-bit, so the page stops answering;
`tests/media/decode_pcm.ts` describes those outputs and does not read them.
Here they are the widened 32-bit samples the label says.

## What is left

H.264 decoding through VideoToolbox on macOS, and HEVC through VA-API and
VideoToolbox;
`ImageDecoder`; a `VideoFrame` imported into WebGPU and copied into a
texture; the tone map an HDR frame's RGB
copy needs; the media elements; capture; `MediaRecorder`; and the four media
nodes of Web Audio, which wait on an element and a stream. The coverage
check owns a declaration once all of it is built, so its list in
`crates/gate/src/groups/media.rs` is this section read the other way.
