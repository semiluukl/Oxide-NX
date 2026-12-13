/* Native stereo PCM output, two page-aligned buffers, owned by one Rust worker. */
#include <switch.h>
#include <stdint.h>
#include <string.h>
#define BUFFER_BYTES 4096
static _Alignas(4096) int16_t pcm[2][BUFFER_BYTES / sizeof(int16_t)];
static AudioOutBuffer buffers[2];
static bool busy[2];
static bool opened;
#define LOCAL_ERROR 0xffffffffu
uint32_t oxide_audio_open(void) {
    if (opened) return LOCAL_ERROR;
    Result rc = audoutInitialize();
    if (R_FAILED(rc)) return rc;
    if (audoutGetSampleRate() != 48000 || audoutGetChannelCount() != 2 || audoutGetPcmFormat() != PcmFormat_Int16) {
        audoutExit(); return LOCAL_ERROR;
    }
    memset(buffers, 0, sizeof(buffers));
    memset(busy, 0, sizeof(busy));
    for (unsigned i = 0; i < 2; ++i) {
        buffers[i].buffer = pcm[i];
        buffers[i].buffer_size = BUFFER_BYTES;
        buffers[i].data_size = BUFFER_BYTES;
    }
    rc = audoutStartAudioOut();
    if (R_FAILED(rc)) { audoutExit(); return rc; }
    opened = true;
    return 0;
}
uint32_t oxide_audio_write(const int16_t *samples) {
    if (!opened) return LOCAL_ERROR;
    /* Reclaim exactly the buffers released by the service before writing again. */
    for (unsigned attempt = 0; attempt < 4; ++attempt) {
        for (unsigned i = 0; i < 2; ++i) {
            if (!busy[i]) {
                memcpy(pcm[i], samples, BUFFER_BYTES);
                armDCacheFlush(pcm[i], BUFFER_BYTES);
                Result rc = audoutAppendAudioOutBuffer(&buffers[i]);
                if (R_SUCCEEDED(rc)) busy[i] = true;
                return rc;
            }
        }
        AudioOutBuffer *released = NULL;
        u32 count = 0;
        Result rc = audoutWaitPlayFinish(&released, &count, 250000000ULL);
        if (R_FAILED(rc)) return rc;
        if (count) {
            if (released == &buffers[0]) busy[0] = false;
            else if (released == &buffers[1]) busy[1] = false;
            else return LOCAL_ERROR;
        }
    }
    return LOCAL_ERROR;
}
void oxide_audio_close(void) {
    if (!opened) return;
    audoutStopAudioOut();
    audoutExit();
    opened = false;
}
