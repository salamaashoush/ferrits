// Chrome's `H264AnnexBToAvcBitstreamConverter`, for the H.264 encoder.

#ifndef FERRITS_H264_AVC_H
#define FERRITS_H264_AVC_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct TsiAvc TsiAvc;

TsiAvc *tsi_avc_new(void);
void tsi_avc_free(TsiAvc *a);

// One chunk of Annex B into length-prefixed NAL units, held by the converter
// until the next call. False where Chrome's converter fails the chunk.
// `changed` says a new `AVCDecoderConfigurationRecord` is ready.
bool tsi_avc_convert(TsiAvc *a, const uint8_t *in, size_t size, const uint8_t **out, size_t *out_size,
                     bool *changed);

// The record the last chunk that changed it made.
const uint8_t *tsi_avc_description(const TsiAvc *a, size_t *size);

#endif
