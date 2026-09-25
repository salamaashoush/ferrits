// `media::SincResampler`, streaming: a caller asks for output frames and it
// asks its reader for input a request at a time, which is how Chrome's
// `decodeAudioData`, its `AudioConverter` and so its Opus encoder resample.
#ifndef TS_SINC_H
#define TS_SINC_H

#include <stdint.h>

typedef void (*TsiSincRead)(void *ctx, float *dst, int32_t frames);

typedef struct TsiSinc TsiSinc;

// `ratio` is input rate over output rate; `request` the frames each read
// asks for, which chooses the kernel as Chrome's does: 32 taps up to 96
// frames, 64 above.
TsiSinc *tsi_sinc_new(double ratio, int32_t request, TsiSincRead read, void *ctx);
void tsi_sinc_free(TsiSinc *r);
void tsi_sinc_resample(TsiSinc *r, float *dst, int32_t frames);
void tsi_sinc_prime_with_silence(TsiSinc *r);
void tsi_sinc_flush(TsiSinc *r);
int32_t tsi_sinc_chunk_size(const TsiSinc *r);
int32_t tsi_sinc_max_input(const TsiSinc *r, int32_t output_frames);

#endif
