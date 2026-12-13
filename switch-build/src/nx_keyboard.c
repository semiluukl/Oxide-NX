#include <switch.h>
#include <switch/applets/swkbd.h>
#include <stddef.h>
#include <stdint.h>

uint32_t oxide_nx_keyboard(const char *initial, uint32_t limit,
                          char *output, size_t output_size) {
    SwkbdConfig config;
    Result rc = swkbdCreate(&config, 0);
    if (R_FAILED(rc)) return rc;
    swkbdConfigMakePresetDefault(&config);
    swkbdConfigSetStringLenMax(&config, limit);
    swkbdConfigSetReturnButtonFlag(&config, 0);
    swkbdConfigSetInitialText(&config, initial);
    swkbdConfigSetOkButtonText(&config, "OK");
    rc = swkbdShow(&config, output, output_size);
    swkbdClose(&config);
    return rc;
}
