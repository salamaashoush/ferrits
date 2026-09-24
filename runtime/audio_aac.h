// AAC, decoded a packet at a time, for `decodeAudioData`. `audio_aac.c` is
// why it answers the numbers it does.
#ifndef TS_AUDIO_AAC_H
#define TS_AUDIO_AAC_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct AacDecoder AacDecoder;

// A decoder for the stream an `AudioSpecificConfig` describes. With none it
// is ADTS, whose every frame carries its own header, or a stream the
// container gives only a rate and a channel count for, which is what FFmpeg
// configures itself from then.
AacDecoder *tsi_aac_open(const uint8_t *config, size_t len, int32_t rate, int32_t channels);
void tsi_aac_close(AacDecoder *d);

// One packet, a raw data block or an ADTS frame. Answers how many frames it
// produced, each channel's at `tsi_aac_channel`, or -1 where the packet does
// not decode.
int32_t tsi_aac_decode(AacDecoder *d, const uint8_t *packet, size_t len);
const float *tsi_aac_channel(const AacDecoder *d, int32_t channel);

// What the last packet decoded as: its channels and its output rate.
int32_t tsi_aac_channels(const AacDecoder *d);
int32_t tsi_aac_rate(const AacDecoder *d);

// The name of what the stream needs and this decoder does not have, or null.
const char *tsi_aac_unbuilt(const AacDecoder *d);

#endif
