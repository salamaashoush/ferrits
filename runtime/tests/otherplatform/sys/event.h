/* Declarations taken from the kqueue man page, so the BSD branch can be
   compiled where there is no kqueue. This proves shapes, not behaviour. */
#ifndef STUB_KQUEUE_H
#define STUB_KQUEUE_H
#include <stdint.h>
#include <time.h>
#define EVFILT_READ  (-1)
#define EVFILT_WRITE (-2)
#define EVFILT_USER  (-10)
#define EV_ADD      0x0001
#define EV_DELETE   0x0002
#define EV_ENABLE   0x0004
#define EV_CLEAR    0x0020
#define EV_EOF      0x8000
#define EV_ERROR    0x4000
#define NOTE_TRIGGER 0x01000000
struct kevent {
  uintptr_t ident;
  int16_t filter;
  uint16_t flags;
  uint32_t fflags;
  intptr_t data;
  void *udata;
};
#define EV_SET(kevp, a, b, c, d, e, f)            \
  do {                                            \
    struct kevent *__kp = (kevp);                 \
    __kp->ident = (uintptr_t)(a);                 \
    __kp->filter = (int16_t)(b);                  \
    __kp->flags = (uint16_t)(c);                  \
    __kp->fflags = (uint32_t)(d);                 \
    __kp->data = (intptr_t)(e);                   \
    __kp->udata = (f);                            \
  } while (0)
int kqueue(void);
int kevent(int kq, const struct kevent *changelist, int nchanges,
           struct kevent *eventlist, int nevents, const struct timespec *timeout);
#endif
