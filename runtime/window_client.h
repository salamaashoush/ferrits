#ifndef TS_WINDOW_CLIENT_H
#define TS_WINDOW_CLIENT_H

#ifdef TS_BROWSER
#include <stdint.h>

// Borrowed until the next host call; a renderer must claim its own host lease.
int32_t tsi_window_canvas(double id);
#else
#include "window.h"

TsiWindow *tsi_window_acquire_id(double id);
double tsi_window_frame_interval(double id);
#endif

#endif
