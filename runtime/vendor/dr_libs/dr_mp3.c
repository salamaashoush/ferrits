// dr_mp3's implementation, compiled as a unit of its own so the strict
// warnings the runtime's own units take are not applied to it. Its float
// synthesis, as FFmpeg's `mp3float` has: without it every sample is rounded
// to sixteen bits on the way out.
#define DR_MP3_IMPLEMENTATION
#define DR_MP3_FLOAT_OUTPUT
#define DR_MP3_NO_STDIO
#include "dr_mp3.h"
