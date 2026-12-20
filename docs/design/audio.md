# Web Audio

The Web Audio API, the standard's interfaces as TypeScript in
`lib/@ferrits/audio/` over an engine in C in `runtime/audio*.c`. The globals a
page has are `lib/global/webaudio/`, and `ferrits:audio` is the same classes
under a specifier. The pinned IDL is `runtime/vendor/w3c/webaudio.idl`.

## Held to Chrome, because node has none

The contract's reference is node, and node has no Web Audio. The reference
here is the page, and the gate's `audio` group runs every fixture under
`tests/audio/` twice: natively under `--rc-check`, and as a module in a
headless Chrome page with Chrome's own implementation
(`crates/gate/src/groups/audio/chrome.mjs`). The two outputs are compared line
by line, numbers to a tolerance a fixture names; without one it is a
millionth. The page is the current Stable release as `just chrome` fetches it,
with the code's own feature defaults, which [media.md](media.md) explains.

That choice decided most of the engine. The standard leaves the rounding to
the implementation: which frame a start time between two frames lands on, the
order the float operations of a ramp run in, when a target has converged. So
the engine is Chrome's algorithms ported rather than the standard's formulas
written fresh:

- The AudioParam timeline is `audio_param_handler.cc`, event for event,
  including the render thread clamping events a lagging control clock timed in
  the past, and a target followed by a ramp rewriting itself as a set value.
- Chrome's x86 build runs the linear ramp, the target approach and the value
  curve four frames at a time in SSE float arithmetic, and the oscillator's
  k-rate kernel with its read position in float. The C does the same
  operations lane by lane, with `FP_CONTRACT OFF` so no fused multiply-add
  rounds differently. Porting the scalar path first left an a-rate detune ramp
  2.7e-4 from the page; the lanes brought it to 3.6e-7.
- Exponentials and powers are fdlibm's, the copy `runtime/vendor/fdlibm/`
  already carries for `Math`: V8's `legacy::pow` is exported as
  `tsi_fdlibm_pow`, which is what Chrome raises an exponential ramp with.
- Periodic waves are Chrome's band-limited tables, three per octave, made by
  an inverse FFT of the coefficients. PFFFT is Chromium's copy; Chrome itself
  has moved to rustfft, and the tables agree to 1e-7.

- Chrome renders with subnormals flushed to zero on the render thread, and
  so does this, around every quantum; the recursive filters' last bits
  depend on it, and so does their speed once a tail decays that far.
- Where Chrome calls the C library (`powf`, `log10f`, `exp`, `sin` in the
  compressor, `cos` in the analyser's window) this calls the same one, so
  a page and a program on one machine agree to the bit; where it calls
  fdlibm this calls fdlibm.

Two places compute the same thing a different way on purpose. The
WaveShaper's 4x resamplers are direct convolutions where Chrome's larger
blocks go through an FFT, which is the same sum without the transform's
rounding. The analyser's FFT is PFFFT where Chrome's is rustfft; the two
agree to the float transform's rounding, which in the bins that hold signal
is a ten-thousandth of a decibel.

What the fixtures measure against the page, worst difference per file:
automation 1.0e-8, oscillators 7.8e-7, sources and mixing 3.9e-7, routing
and delay 1.2e-7, biquad and IIR filters exact, WaveShaper 5.0e-7,
compressor 1.8e-7, analyser 1.0e-4 dB, convolver 1.0e-5 (both it and the
page a few millionths from the exact convolution in double), panner
1.2e-7, HRTF 1.0e-6, decoding 2.0e-7, the script processor, events and
exceptions exact.

## Decoding and the database

`decodeAudioData` is `audio_decode.c`, and a page's answer is what FFmpeg
and Chrome's `AudioBuffer` make of the bytes, so that is what this makes:
WAV in each format FFmpeg reads for it, with the integer ones scaled to
float differently either side of zero as Chrome scales them and a 64-bit
float file refused as Chrome refuses it; FLAC through dr_flac, MP3 through
dr_mp3's float synthesis, Ogg Vorbis through stb_vorbis, and Ogg Opus through
libopus at the commit Chromium pins, which is the library Chrome decodes it
with, built as Chromium builds it on x86 (`media.md`), so its samples are the
page's to the bit. How many Opus frames come out is FFmpeg's `oggparseopus.c`:
the pre-skip off the front, the last page's granule off the end, the header's
output gain applied, and five-point-one in the order FFmpeg's wrapper asks the
decoder for. How many frames an
Ogg Vorbis stream answers is FFmpeg's arithmetic rather than the granule
position's: its demuxer trims the last packet by what its own timestamps
overshoot, counting the priming packet when the whole stream is one page,
and Chrome drops that many frames. A short sound effect therefore loses up
to a packet in a page, and here too. The resampling to the context's rate
is `media::SincResampler` with the 32-tap kernel and, on a machine with
AVX2 and FMA, Chrome's fused-multiply-add lanes. The decode runs on the
pool with the program's buffer transferred into it.

Which resampler a page uses has changed under it twice, and this one is
Chrome 155's, the same to the last bit over every output measured. Chrome
152 and 153 resample with Blink's own `SincResampler`, whose blocks are 512
frames and which, once the source runs out, convolves what the previous
block left in its buffer rather than zeros, so the last few dozen outputs
of a resampled decode differ from these by about 1e-3. Chrome 154 moved to
this resampler asking 96 frames at a time, whose index lands on the other
side of an exact integer every 320 outputs at 22050 to 48000 Hz; 155
asks 64. A distribution's Chromium can lag stable by releases, which is why
the decode fixtures compare a file at its own rate and hold the resampler
to the page separately.

Matroska and WebM are FFmpeg's `matroskadec.c` for the first audio track:
Opus and Vorbis as in Ogg, FLAC behind its `CodecPrivate` metadata, MP3 a
frame at a time with no LAME tag read, the three PCM ids with `BitDepth`
choosing the decoder, and a `WAVEFORMATEX` under `A_MS/ACM`. Chromium's
FFmpeg undoes header stripping and no other encoding: a zlib, bzip2 or LZO
frame, or an encrypted one, reaches the decoder as its bytes and decodes as
noise in a page and here. What is trimmed is Chrome's `AudioDiscardHelper`
run over each decoded packet: `CodecDelay` becomes the decoder's delay and
comes off the front, and a block's `DiscardPadding` comes off its own end,
or its front on the first packet. With a delay the end is taken that many
frames later, from a packet that never comes when the stream stops, so an
MP3 muxed by FFmpeg keeps its encoder's padding in a page; a delay of a
packet or more drops the last packet whole. A QuickTime sound description
under `A_QUICKTIME` is read as FFmpeg reads it, the fourcc looked up in its
QuickTime audio tags with the first match winning and the track's channels
and rate kept: the PCM ones and MP3 decode, a description missing its size
is read as though it were in front, and eight-bit `twos` and `sowt` are
`pcm_s8`, which Chrome's FFmpeg has no decoder for, so both refuse, as every
compressed fourcc but MP3 does. MP3's samples are dr_mp3's and Vorbis's stb_vorbis's,
within 1.5e-7 of FFmpeg's `mp3float` and `vorbis`, which differ in their
order of summation, and of the Symphonia decoder Chrome 152 decodes MP3 and
FLAC with on Linux.

MP4 and QuickTime are FFmpeg's `mov.c` for the first audio track: MP3,
Opus, FLAC, Vorbis under its `esds` object type, and the PCM sample
descriptions Chrome has a decoder for, `ipcm`, `lpcm` and QuickTime's with
`enda` among them; a big-endian `in32` and an `fl64` are refused as a page
refuses them. A raw PCM track is read in runs of at most 1024 frames, which
is how FFmpeg cuts its chunks. The edit list is `mov_fix_index`'s: a packet
wholly before the edit is marked for discard and counted into the first
packet's skip along with the rest of the way into the edit, and the last
packet carries what runs past the edit's end, from its sample table
duration and, for MP3, the parser's frame. Chrome's helper takes the skip
twice, as the codec's delay and as the first packet's front, except that a
delay covering the whole first packet drops that front, and a delay of a
packet or more drops the last packet where it carries an end. Opus loses its
pre-skip inside FFmpeg's decoder and the skip in the helper, and Vorbis's
first packet answers nothing. A fragmented file's samples carry no edit.
`tests/audio/decode_mp4.ts` holds thirty-six files and edits to the page.

AAC is `audio_aac.c`, a decoder of this project's own written from ISO/IEC
14496-3, since FFmpeg's is LGPL and this runtime is MIT. A page decodes
AAC with FFmpeg's floating-point decoder, so where the standard leaves room
this takes FFmpeg's choice, and its samples are within 1e-6 of a page's:
PNS's noise is FFmpeg's generator drawn in its order, M/S skips a band either
channel fills with noise, a window sequence the standard forbids overlaps as
FFmpeg overlaps it, TNS's coefficients are the eight-decimal values FFmpeg
tabulates rather than the sines they round (four differ in the last bit, and
an all-pole filter amplifies that past the tolerance), Main's predictors
round on the float's bits, and the channels come out in FFmpeg's order,
sorted by channel mask, whether an indexed configuration or a program config
element placed them. LC, Main, LTP, SSR read as FFmpeg reads it with its
gain control ignored, pulses, coupling channels at all three points, and
960-sample frames are built. Chrome gives the decoder no delay for AAC and
then trims the last buffer to what its packet says it lasts, in rounded
microseconds against truncated ones, falling back to the file's duration
outside ADTS: ADTS keeps its encoder's priming whole, MP4 takes the edit
list's skip and end through the helper, and Matroska, whose `CodecDelay`
Chrome ignores for AAC, keeps the priming and loses the end of its last frame
to a packet duration counted in whole milliseconds. Bytes between two ADTS
frames that are not an ID3 tag end the decode, FFmpeg's parser running them
into one packet with the rest of the file. `tests/audio/decode_aac.ts` holds
twenty-five files to the page; Main, LTP, pulses, coupling and 960-sample
frames there are FFmpeg's LC with its bits rewritten, since no encoder here
writes them, and the ISO/IEC 14496-26 conformance streams for each were
measured against Chrome too.

The error-resilient object types are the ones FFmpeg decodes, and refused
where it refuses. ER AAC LC is LC in the error-resilient syntax: the
configuration's elements in its order with no element ids, and TNS's data
after gain control's. The low-delay coder has one window and 512 or 480
samples a frame, and FFmpeg takes a 480-sample frame through its 512-point
transform and keeps the first 480, which is not what the standard says and is
what a page answers. A stream naming the resilience tools or an
error-protection configuration fails, and so does a low-delay frame asking
for LTP, which ends the decode there with what came before it, as Chrome's
does. ELD drops the window, pulse and gain control fields, always shares a
pair's window, and overlaps four frames through a window the standard gives
as coefficients, `runtime/audio_aac_eld.h`; low-delay SBR is what FFmpeg does
not decode, and fails. `tests/audio/decode_er_aac.ts` holds eight files to
Chrome, and on ISO/IEC 14496-26's ER LC, LD and ELD streams the two agree to
3e-7.

HE-AAC and HE-AAC v2 are spectral band replication and parametric stereo
over that core, again with FFmpeg's choices. The QMF banks are DCT-IVs in
FFmpeg's arrangement, whose downsampled synthesis sits half a sample from
the standard's. The covariance, the high-band generator and the energy sums
keep the lane order of FFmpeg's SSE kernels, because SBR's prediction and
gains amplify a change in a sum's last bit: moving one bit in one analysis
coefficient moved al_sbr_sr_44_2 by 3.5e-6. Parametric stereo is FFmpeg's
full decoder rather than the baseline one, so 34 stereo bands, mixing
procedure B and the phase parameters are built. It runs over 32 slots
whether the frame has 30 or 32, and its hybrid analysis is FFmpeg's FMA3
kernel on a machine with FMA3 and its SSE one otherwise, the choice the
page makes on the same machine. The QMF synthesis window is chosen the same
way, since FFmpeg's `vector_fmul_add` fuses there too. Mono HE-AAC comes out as two channels of
parametric stereo whether or not the stream carries any, which is FFmpeg's
too. `tests/audio/decode_he_aac.ts` holds eleven files to Chrome at a
tolerance of 5e-5, since FFmpeg's C build and its x86 build differ by as
much as 1.4e-5 on them; this decoder is within 1.8e-6 of Chrome. libfdk-aac
writes only baseline parametric stereo, so the eleventh is its HE-AAC v2
with every frame's parametric stereo rewritten to reach each mode, each
switch between them, a frame with none and one that overruns its extension.
The conformance streams al_sbr_* and al_sbr_ps_* are within 8e-7 of FFmpeg
but for two whose prediction is steep, at 4.3e-6 and 3.4e-6.

The decoder is faster than FFmpeg's. The FFT is a Stockham transform over
split real and imaginary halves, its stages four points at a time and the
DCT-IV's rotation folded into the first. Codewords unpack from tables with
their sign bits read at once, and SBR's windows and transposes and
parametric stereo's all-pass links run four lanes wide, the all-pass state
kept with the band innermost for it. Every lane does the arithmetic the
scalar code did in the order it did it, so none of that moved a bit of the
output. On 46 s of stereo, LC takes 81M cycles to FFmpeg's 140M, HE-AAC
137M to 173M and HE-AAC v2 135M to 172M, FFmpeg's figures being `ffmpeg -f
null` less its cost on a file of a few frames. Of what is left, the TNS
filter is the part that cannot go faster without leaving FFmpeg's order:
every output waits on the one before it through a chain of additions.

The HRTF database is Chrome's `Composite.flac`, decoded and resampled the
same way and built into 3840 kernels on a thread of its own the first time
a context at that rate chooses HRTF. A realtime context passes its input
through until it is built, an offline one waits for it, and every context
at the rate shares it.

Where the page and the standard disagree the page wins, and each is named in
`contract.md`: a buffer's samples are shared with a node playing them rather
than acquired, and an offline destination's `channelCount` may change.

## Two threads, and the render thread never waits

The standard describes a control thread and a rendering thread, and this is
that. The control thread is the loop's: every call is validated there and
throws there, and what it changes is a message. The render thread is SDL's
device callback for an `AudioContext`, a thread of its own for an
`OfflineAudioContext`, and a paced thread of its own for a context with
nowhere to play (`sinkId: { type: "none" }`, or a machine with no device).

- **Messages** go through an unbounded single-producer single-consumer queue.
  The render thread only moves its cursor; the control thread reuses the nodes
  the cursor has passed. Neither side waits and the render thread frees
  nothing.
- **Parameters** are the one structure both threads read: the timeline is
  guarded by a spinlock the control thread takes and the render thread only
  tries, keeping last quantum's value when it finds it held, which is Chrome's
  answer to the same race. Curves the render thread drops from a timeline are
  parked for the control thread to free under the lock.
- **Notices** go back through a lock-free stack of records embedded in what
  they are about: a node carries the notice that it ended, an edge carries the
  one that frees it. Pushing allocates nothing. The first push after the stack
  was empty posts one completion to the loop (`tsi_pool_post`); the loop drains
  the whole batch.
- **TypeScript hears back** through one dispatcher closure that captures
  nothing, registered once, which reads events out of a list by context id.
  A context with something still owed to it (running, rendering, a promise
  pending, a source playing) is held in a module-level map, so a program may
  drop its own reference and still hear `ended`. Nothing in C holds a
  TypeScript object, so no reference cycle crosses the boundary.
- **The loop stays up** while a realtime context runs, while an offline one
  renders and while a request is pending, through `tsi_pool_hold`: a running
  `AudioContext` keeps a program alive the way an open socket does, and
  `close()` lets it end.

## An offline render, a buffer at a time

Web Audio 1.1 lets `startRendering(chunkSize)` render the next piece of an
offline context into a buffer of its own, and lets a context have no length
at all, rendering for as long as it is asked. Chrome has neither yet, so the
standard is the reference and `tests/audio/offline_chunks.ts` holds it to
itself: the pieces put together are the render done in one call, sample for
sample.

The offline thread renders each buffer `startRendering` hands it, in the order
asked, and waits between them. A piece is rounded up to whole quanta, which is
what keeps every piece on a quantum boundary. The one place this reads the
standard differently is the last piece of a context with a length: the
standard rounds that remainder up too, which would make `startRendering()`
answer a buffer longer than the length, where Chrome answers exactly the
length. The remainder is not rounded.

`close()` stops the render between two quanta. What was asked of it and not
rendered, pieces and scheduled suspensions both, is rejected with
`InvalidStateError`: the standard leaves those promises pending for good, and
rejecting them is what it does to the same promises when a page unloads. A
context with a length fires `complete` for every piece, since the standard
nests that event under the length; one without never does.

## The graph, a quantum at a time

Nodes render in the order a depth-first walk of their inputs gives,
recomputed when a connection changes. An edge back into a node still being
walked reads what that node made last quantum, which is Chrome's pull model
meeting a cycle: the node met again answers with the output it already has.
The standard mutes a cycle without a `DelayNode`; Chrome does not, and the
page wins (`contract.md`).

Every bus borrows its channels from a per-engine pool, one render quantum
each with its count in the cache line before it, and gives them back as soon
as its last reader has read. The next node writes into storage still in
cache. A unity gain or the destination passes its input's storage through as
its output with no copy, and an input fed by one connection of the right
channel count is that connection's storage. A node whose inputs are silent
and whose tail has run out is not asked to render at all, so an idle graph
costs almost nothing. "Run out" is Chrome's comparison exactly: the end of
the last quantum with sound in, plus the node's latency and tail as they
stand now, before the current time. A WaveShaper's curve that sounds at
zero is a tail with no end, and its oversampling a latency.

A node goes when the program has let go of it, nothing is connected into it,
and it is not a source still playing or a processor still sounding its tail.
The render thread unlinks it and sends it back as a notice; the control
thread frees it.

## A worklet is the context's own thread

`audioWorklet.addModule` names a file the compiler compiled into the binary
as an entry point of its own, the way `new Worker` does: `loader.rs` reads
the specifier, `Graph::worklet_modules` keys each file by what the running
program passes (the literal, or the absolute path a `new URL(...,
import.meta.url)` comes to), and `ts_set_worklet_modules` hands the table to
`runtime/audio_worklet.c`. Adding a module is running a function rather than
fetching and evaluating a script. A module is evaluated once per global
scope, and one whose top level throws is reported and still resolves, which
is Chrome's: the promise answers whether the script was fetched.

A file an `addModule` reached, and every file it imports, is in the worklet's
realm. A name such a file leaves unresolved is looked up in `WORKLET_SOURCES`
(`crates/ferrits/src/api/libs.rs`) before `GLOBAL_SOURCES`, so `sampleRate`,
`currentFrame`, `registerProcessor` and `AudioWorkletProcessor` are globals
there and nowhere else, and `AudioWorkletNodeOptions` is the processor's
half of the type in one realm and the node's in the other. The scope is
`lib/global/audioworklet/`, bound once per worklet because a worklet-only
file's bindings are thread-local, so two contexts are two scopes.

Each context with a worklet has a thread of its own running a loop, and the
graph renders there from the first `addModule` on. The device callback, the
null sink and an offline render hand it each render and wait, which is
Chrome's output-buffer bypass rather than its default FIFO: the latency is
the one a context with no worklet has, and an offline render hands over 32
quanta at a time so the wait is paid once a batch. A render with no worklet
never crosses.

An `AudioWorkletNode` is an engine node whose `process` runs on that thread
and calls a step closure the scope's TypeScript bound: it copies the inputs
and the parameters into the processor's arrays, calls `process`, and copies
the outputs back, which is Chrome's `AudioWorkletProcessor::Process`. The
arrays are kept across quanta and made again only when a shape changes, and
a parameter's array is one long where every frame of the quantum holds one
value, both Chrome's. What else follows Chrome, each checked against the page
by `tests/audio/worklet_processor/`:

- The options a processor's constructor is handed are the node's dictionary
  as Chrome serialises it, `parameterData` keys the node has no parameter for
  included. They cross as numbers and shared strings.
- One input and one output with no `outputChannelCount` is the dynamic
  channel count; an unconnected input is an empty array; the outputs are
  zeroed before `process`; the processor lives until `process` answers false
  with nothing connected, and until then its tail is infinite.
- A registration is visible to the main thread when a notice says so, which
  is when Chrome's posted task would make it visible, never earlier through
  a shared read.
- `onprocessorerror` hears an `ErrorEvent` of type `error`, which is
  Chrome's wiring (`DEFINE_ATTRIBUTE_EVENT_LISTENER(processorerror, kError)`)
  rather than the standard's `processorerror`. The message is the report V8
  prints, or the constructor's failure Chrome names.

A node's port and its processor's are the two ends of one conversation,
and what crosses it is typed by the processor's name, the way a worker's is by
its file (`crates/ferrits/src/infer/ports.rs`). The node's end is `node.port`
where `node` is a `const` a `new AudioWorkletNode(context, "name")` made, or
any instance of a subclass whose constructor hands `super` the name; the
processor's is `this.port` in a class `registerProcessor` names. Each end's
`message` listener annotation is what the other end sends. A `port` read that
reaches no name is refused once any pair is narrower than `number`, since a
message copied as the wrong type is memory the other thread reads as
something else. Neither end holds a loop: the context decides how long a
program lives, so an offline render that has finished ends the program with
its ports still open.

The worklet has a conversation of its own besides its nodes':
`audioWorklet.port` on the main thread and `port` on the global scope, which
the standard declares and Chrome has not built through 155. One conversation
a program, keyed by the empty processor name: every context's scope is made of
the same files, so the two listeners' annotations type it as a node's port is
typed. Asking for the port starts the worklet's thread, the scope existing from
the worklet's making in the standard, and what the main thread sends before
any module is added waits for the scope to listen, which is what a port does
(`tests/audio/worklet_scope_port/`, held to its own last line).

`processorOptions` is an `unknown` to both sides, as the standard's `any`
is here, and it is copied on the main thread the way a message is
(`ts_clone_unknown`), then handed to the processor's constructor, which holds
the only reference. What is not an object is the page's `TypeError`, and a
value no walk copies is its `DataCloneError`; the page's message for a
function carries the function's source text, which a compiled program does
not have, and ours says what could not be copied instead.

Two of Chrome's answers are not built, and a program that depends on either
diverges. The arrays a processor is handed are frozen there and are not here,
because `Object.freeze` is not built. A `processorerror` from `process`
carries the script's URL, line and column there and `""` and zeros here,
because an `Error` carries no location.

## What links what

Six units, split so a program pays for what it reaches. `audio_data.c` is an
`AudioBuffer`'s samples and the counted handle, and needs no context and no
loop. `audio.c` is the engine and owns the loop. `audio_param.c`,
`audio_nodes.c` and `audio_wave.c` are the timeline, the processors and the
periodic waves. `audio_device.c` is SDL, reached only by an `AudioContext`,
so an offline render links no SDL; the driver links SDL where the module
names `ts_audio_device_`. SDL's audio subsystem is counted: the device a
context opens holds the reference the probe for its rate took, and closing
the context gives it back.

## What is left

Built: `AudioContext` and `OfflineAudioContext` with suspend, resume and
close, rendering in pieces and without a length, `setSinkId` and `AudioPlaybackStats`, `AudioWorklet` with
`AudioWorkletNode` and `AudioParamMap`, `AudioBuffer`, `AudioParam` with
every automation, `GainNode`,
`OscillatorNode`, `PeriodicWave`, `ConstantSourceNode`,
`AudioBufferSourceNode`, `BiquadFilterNode`, `IIRFilterNode`, `DelayNode`,
`StereoPannerNode`, `ChannelSplitterNode`, `ChannelMergerNode`,
`WaveShaperNode`, `DynamicsCompressorNode`, `AnalyserNode`, `ConvolverNode`,
`PannerNode` with both models and the listener, the destination,
`ScriptProcessorNode`, and `decodeAudioData` over WAV, FLAC, MP3, Ogg Vorbis,
Ogg Opus, AAC in ADTS, and Matroska, WebM, MP4 and QuickTime with each codec a
page decodes from them.

A `ScriptProcessorNode` is Chrome's double buffer: the program's event is
told on the loop when a buffer fills, an offline render waits for its
answer and a realtime one does not, and the node is silent and says
nothing unless the destination pulls it, which is Chrome's too.

Every format a page decodes is built. The media element
and media stream
nodes need an element and a stream this runtime does not have, and so do
`AudioContext`'s four factories for them. The IDL coverage check owns an
interface once all of it is built, so its list is this section read the other
way: everything but `AudioContext`, those four nodes and their options. What
a file an `addModule` reached sees on its global object, `AudioWorkletGlobalScope`,
`AudioWorkletProcessor` and `AudioParamDescriptor`, is checked in such a file,
which the probe reaches through `addModule` the way a program does.
