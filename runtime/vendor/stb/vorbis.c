// stb_vorbis's implementation, compiled as a unit of its own so the strict
// warnings the runtime's own units take are not applied to it, reading from
// memory only.
#define STB_VORBIS_NO_STDIO
#define STB_VORBIS_NO_PUSHDATA_API
#include "stb_vorbis.c"
