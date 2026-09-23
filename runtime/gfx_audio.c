// `tsllvm:raylib/audio`, one wrapper per raylib entry point in it.
//
// Written by `runtime/vendor/raylib/genshim.py` from `raylib.h`, which is
// the only place to change any of it: the same parse writes the member
// table, the runtime table and the TypeScript over them, so the four cannot
// disagree about arity. `runtime/gfx.c` beside this is the hand-written
// half, and `runtime/gfx.h` carries what they share.
//
// The marshalling is described at the top of the generator. In short: a
// value struct arrives flattened or through a `Float64Array` window and
// leaves through one, a `Color` is one `i64` as 0xRRGGBBAA, and anything
// holding a pointer of its own is malloc'd once and travels as an `i64`.
#include "gfx.h"

int32_t ts_gfx_is_audio_device_ready(void) {
    return IsAudioDeviceReady() ? 1 : 0;
}

void ts_gfx_set_master_volume(double volume) {
    SetMasterVolume((float)volume);
}

double ts_gfx_get_master_volume(void) {
    return (double)(GetMasterVolume());
}

int64_t ts_gfx_load_wave(TsString *fileName) {
    Wave r = LoadWave(tsi_cstr(fileName));
    if (r.data == NULL) tsi_gfx_fail("LoadWave");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_wave_from_memory(TsString *fileType, TsArray *fileData, int64_t dataSize) {
    Wave r = LoadWaveFromMemory(tsi_cstr(fileType), (unsigned char *)tsi_gfx_data(fileData), (int)(dataSize));
    if (r.data == NULL) tsi_gfx_fail("LoadWaveFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

int32_t ts_gfx_is_wave_valid(int64_t wave) {
    return IsWaveValid(*(Wave *)(intptr_t)wave) ? 1 : 0;
}

int64_t ts_gfx_load_sound(TsString *fileName) {
    Sound r = LoadSound(tsi_cstr(fileName));
    if (r.frameCount == 0) tsi_gfx_fail("LoadSound");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_sound_from_wave(int64_t wave) {
    Sound r = LoadSoundFromWave(*(Wave *)(intptr_t)wave);
    if (r.frameCount == 0) tsi_gfx_fail("LoadSoundFromWave");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_sound_alias(int64_t source) {
    Sound r = LoadSoundAlias(*(Sound *)(intptr_t)source);
    if (r.frameCount == 0) tsi_gfx_fail("LoadSoundAlias");
    return tsi_gfx_box(&r, sizeof r);
}

int32_t ts_gfx_is_sound_valid(int64_t sound) {
    return IsSoundValid(*(Sound *)(intptr_t)sound) ? 1 : 0;
}

void ts_gfx_update_sound(int64_t sound, TsArray *data, int64_t frameCount) {
    UpdateSound(*(Sound *)(intptr_t)sound, (unsigned char *)tsi_gfx_data(data), (int)(frameCount));
}

void ts_gfx_unload_wave(int64_t wave) {
    UnloadWave(*(Wave *)(intptr_t)wave);
    tsi_gfx_unbox(wave);
}

void ts_gfx_unload_sound(int64_t sound) {
    UnloadSound(*(Sound *)(intptr_t)sound);
    tsi_gfx_unbox(sound);
}

void ts_gfx_unload_sound_alias(int64_t alias) {
    UnloadSoundAlias(*(Sound *)(intptr_t)alias);
    tsi_gfx_unbox(alias);
}

int32_t ts_gfx_export_wave(int64_t wave, TsString *fileName) {
    return ExportWave(*(Wave *)(intptr_t)wave, tsi_cstr(fileName)) ? 1 : 0;
}

int32_t ts_gfx_export_wave_as_code(int64_t wave, TsString *fileName) {
    return ExportWaveAsCode(*(Wave *)(intptr_t)wave, tsi_cstr(fileName)) ? 1 : 0;
}

void ts_gfx_play_sound(int64_t sound) {
    PlaySound(*(Sound *)(intptr_t)sound);
}

void ts_gfx_stop_sound(int64_t sound) {
    StopSound(*(Sound *)(intptr_t)sound);
}

void ts_gfx_pause_sound(int64_t sound) {
    PauseSound(*(Sound *)(intptr_t)sound);
}

void ts_gfx_resume_sound(int64_t sound) {
    ResumeSound(*(Sound *)(intptr_t)sound);
}

int32_t ts_gfx_is_sound_playing(int64_t sound) {
    return IsSoundPlaying(*(Sound *)(intptr_t)sound) ? 1 : 0;
}

void ts_gfx_set_sound_volume(int64_t sound, double volume) {
    SetSoundVolume(*(Sound *)(intptr_t)sound, (float)volume);
}

void ts_gfx_set_sound_pitch(int64_t sound, double pitch) {
    SetSoundPitch(*(Sound *)(intptr_t)sound, (float)pitch);
}

void ts_gfx_set_sound_pan(int64_t sound, double pan) {
    SetSoundPan(*(Sound *)(intptr_t)sound, (float)pan);
}

int64_t ts_gfx_wave_copy(int64_t wave) {
    Wave r = WaveCopy(*(Wave *)(intptr_t)wave);
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_wave_crop(int64_t wave, int64_t initFrame, int64_t finalFrame) {
    WaveCrop((Wave *)(intptr_t)wave, (int)(initFrame), (int)(finalFrame));
}

void ts_gfx_wave_format(int64_t wave, int64_t sampleRate, int64_t sampleSize, int64_t channels) {
    WaveFormat((Wave *)(intptr_t)wave, (int)(sampleRate), (int)(sampleSize), (int)(channels));
}

int64_t ts_gfx_load_music_stream(TsString *fileName) {
    Music r = LoadMusicStream(tsi_cstr(fileName));
    if (r.ctxData == NULL) tsi_gfx_fail("LoadMusicStream");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_music_stream_from_memory(TsString *fileType, TsArray *data, int64_t dataSize) {
    Music r = LoadMusicStreamFromMemory(tsi_cstr(fileType), (unsigned char *)tsi_gfx_data(data), (int)(dataSize));
    if (r.ctxData == NULL) tsi_gfx_fail("LoadMusicStreamFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

int32_t ts_gfx_is_music_valid(int64_t music) {
    return IsMusicValid(*(Music *)(intptr_t)music) ? 1 : 0;
}

void ts_gfx_unload_music_stream(int64_t music) {
    UnloadMusicStream(*(Music *)(intptr_t)music);
    tsi_gfx_unbox(music);
}

void ts_gfx_play_music_stream(int64_t music) {
    PlayMusicStream(*(Music *)(intptr_t)music);
}

int32_t ts_gfx_is_music_stream_playing(int64_t music) {
    return IsMusicStreamPlaying(*(Music *)(intptr_t)music) ? 1 : 0;
}

void ts_gfx_update_music_stream(int64_t music) {
    UpdateMusicStream(*(Music *)(intptr_t)music);
}

void ts_gfx_stop_music_stream(int64_t music) {
    StopMusicStream(*(Music *)(intptr_t)music);
}

void ts_gfx_pause_music_stream(int64_t music) {
    PauseMusicStream(*(Music *)(intptr_t)music);
}

void ts_gfx_resume_music_stream(int64_t music) {
    ResumeMusicStream(*(Music *)(intptr_t)music);
}

void ts_gfx_seek_music_stream(int64_t music, double position) {
    SeekMusicStream(*(Music *)(intptr_t)music, (float)position);
}

void ts_gfx_set_music_volume(int64_t music, double volume) {
    SetMusicVolume(*(Music *)(intptr_t)music, (float)volume);
}

void ts_gfx_set_music_pitch(int64_t music, double pitch) {
    SetMusicPitch(*(Music *)(intptr_t)music, (float)pitch);
}

void ts_gfx_set_music_pan(int64_t music, double pan) {
    SetMusicPan(*(Music *)(intptr_t)music, (float)pan);
}

double ts_gfx_get_music_time_length(int64_t music) {
    return (double)(GetMusicTimeLength(*(Music *)(intptr_t)music));
}

double ts_gfx_get_music_time_played(int64_t music) {
    return (double)(GetMusicTimePlayed(*(Music *)(intptr_t)music));
}

int64_t ts_gfx_load_audio_stream(int64_t sampleRate, int64_t sampleSize, int64_t channels) {
    AudioStream r = LoadAudioStream((unsigned int)(sampleRate), (unsigned int)(sampleSize), (unsigned int)(channels));
    if (r.buffer == NULL) tsi_gfx_fail("LoadAudioStream");
    return tsi_gfx_box(&r, sizeof r);
}

int32_t ts_gfx_is_audio_stream_valid(int64_t stream) {
    return IsAudioStreamValid(*(AudioStream *)(intptr_t)stream) ? 1 : 0;
}

void ts_gfx_unload_audio_stream(int64_t stream) {
    UnloadAudioStream(*(AudioStream *)(intptr_t)stream);
    tsi_gfx_unbox(stream);
}

void ts_gfx_update_audio_stream(int64_t stream, TsArray *data, int64_t frameCount) {
    UpdateAudioStream(*(AudioStream *)(intptr_t)stream, (unsigned char *)tsi_gfx_data(data), (int)(frameCount));
}

int32_t ts_gfx_is_audio_stream_processed(int64_t stream) {
    return IsAudioStreamProcessed(*(AudioStream *)(intptr_t)stream) ? 1 : 0;
}

void ts_gfx_play_audio_stream(int64_t stream) {
    PlayAudioStream(*(AudioStream *)(intptr_t)stream);
}

void ts_gfx_pause_audio_stream(int64_t stream) {
    PauseAudioStream(*(AudioStream *)(intptr_t)stream);
}

void ts_gfx_resume_audio_stream(int64_t stream) {
    ResumeAudioStream(*(AudioStream *)(intptr_t)stream);
}

int32_t ts_gfx_is_audio_stream_playing(int64_t stream) {
    return IsAudioStreamPlaying(*(AudioStream *)(intptr_t)stream) ? 1 : 0;
}

void ts_gfx_stop_audio_stream(int64_t stream) {
    StopAudioStream(*(AudioStream *)(intptr_t)stream);
}

void ts_gfx_set_audio_stream_volume(int64_t stream, double volume) {
    SetAudioStreamVolume(*(AudioStream *)(intptr_t)stream, (float)volume);
}

void ts_gfx_set_audio_stream_pitch(int64_t stream, double pitch) {
    SetAudioStreamPitch(*(AudioStream *)(intptr_t)stream, (float)pitch);
}

void ts_gfx_set_audio_stream_pan(int64_t stream, double pan) {
    SetAudioStreamPan(*(AudioStream *)(intptr_t)stream, (float)pan);
}

void ts_gfx_set_audio_stream_buffer_size_default(int64_t size) {
    SetAudioStreamBufferSizeDefault((int)(size));
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

int64_t ts_gfx_get_audio_stream_sample_rate(int64_t h) {
    return (int64_t)(((AudioStream *)(intptr_t)h)->sampleRate);
}

void ts_gfx_set_audio_stream_sample_rate(int64_t h, int64_t v) {
    ((AudioStream *)(intptr_t)h)->sampleRate = (unsigned int)(v);
}

int64_t ts_gfx_get_audio_stream_sample_size(int64_t h) {
    return (int64_t)(((AudioStream *)(intptr_t)h)->sampleSize);
}

void ts_gfx_set_audio_stream_sample_size(int64_t h, int64_t v) {
    ((AudioStream *)(intptr_t)h)->sampleSize = (unsigned int)(v);
}

int64_t ts_gfx_get_audio_stream_channels(int64_t h) {
    return (int64_t)(((AudioStream *)(intptr_t)h)->channels);
}

void ts_gfx_set_audio_stream_channels(int64_t h, int64_t v) {
    ((AudioStream *)(intptr_t)h)->channels = (unsigned int)(v);
}

int64_t ts_gfx_get_music_stream(int64_t h) {
    return (int64_t)(intptr_t)&((Music *)(intptr_t)h)->stream;
}

int64_t ts_gfx_get_music_frame_count(int64_t h) {
    return (int64_t)(((Music *)(intptr_t)h)->frameCount);
}

void ts_gfx_set_music_frame_count(int64_t h, int64_t v) {
    ((Music *)(intptr_t)h)->frameCount = (unsigned int)(v);
}

int32_t ts_gfx_get_music_looping(int64_t h) {
    return ((Music *)(intptr_t)h)->looping ? 1 : 0;
}

void ts_gfx_set_music_looping(int64_t h, int32_t v) {
    ((Music *)(intptr_t)h)->looping = (bool)(v != 0);
}

int64_t ts_gfx_get_music_ctx_type(int64_t h) {
    return (int64_t)(((Music *)(intptr_t)h)->ctxType);
}

void ts_gfx_set_music_ctx_type(int64_t h, int64_t v) {
    ((Music *)(intptr_t)h)->ctxType = (int)(v);
}

int64_t ts_gfx_get_sound_stream(int64_t h) {
    return (int64_t)(intptr_t)&((Sound *)(intptr_t)h)->stream;
}

int64_t ts_gfx_get_sound_frame_count(int64_t h) {
    return (int64_t)(((Sound *)(intptr_t)h)->frameCount);
}

void ts_gfx_set_sound_frame_count(int64_t h, int64_t v) {
    ((Sound *)(intptr_t)h)->frameCount = (unsigned int)(v);
}

int64_t ts_gfx_get_wave_frame_count(int64_t h) {
    return (int64_t)(((Wave *)(intptr_t)h)->frameCount);
}

void ts_gfx_set_wave_frame_count(int64_t h, int64_t v) {
    ((Wave *)(intptr_t)h)->frameCount = (unsigned int)(v);
}

int64_t ts_gfx_get_wave_sample_rate(int64_t h) {
    return (int64_t)(((Wave *)(intptr_t)h)->sampleRate);
}

void ts_gfx_set_wave_sample_rate(int64_t h, int64_t v) {
    ((Wave *)(intptr_t)h)->sampleRate = (unsigned int)(v);
}

int64_t ts_gfx_get_wave_sample_size(int64_t h) {
    return (int64_t)(((Wave *)(intptr_t)h)->sampleSize);
}

void ts_gfx_set_wave_sample_size(int64_t h, int64_t v) {
    ((Wave *)(intptr_t)h)->sampleSize = (unsigned int)(v);
}

int64_t ts_gfx_get_wave_channels(int64_t h) {
    return (int64_t)(((Wave *)(intptr_t)h)->channels);
}

void ts_gfx_set_wave_channels(int64_t h, int64_t v) {
    ((Wave *)(intptr_t)h)->channels = (unsigned int)(v);
}
