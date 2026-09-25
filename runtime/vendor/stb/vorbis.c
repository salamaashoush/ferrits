// stb_vorbis's implementation, compiled as a unit of its own so the strict
// warnings the runtime's own units take are not applied to it, reading from
// memory only. The push API is WebCodecs' `AudioDecoder`, a packet at a time.
#define STB_VORBIS_NO_STDIO
#include "stb_vorbis.c"
