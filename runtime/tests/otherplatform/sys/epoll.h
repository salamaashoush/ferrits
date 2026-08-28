/* Declarations taken from the Linux man pages, so the epoll branch can be
   compiled where there is no epoll. This proves shapes, not behaviour. */
#ifndef STUB_EPOLL_H
#define STUB_EPOLL_H
#include <stdint.h>
#define EPOLL_CLOEXEC 02000000
enum EPOLL_EVENTS {
  EPOLLIN = 0x001, EPOLLPRI = 0x002, EPOLLOUT = 0x004,
  EPOLLERR = 0x008, EPOLLHUP = 0x010, EPOLLRDHUP = 0x2000,
  EPOLLET = (int)0x80000000
};
#define EPOLL_CTL_ADD 1
#define EPOLL_CTL_DEL 2
#define EPOLL_CTL_MOD 3
typedef union epoll_data { void *ptr; int fd; uint32_t u32; uint64_t u64; } epoll_data_t;
struct epoll_event { uint32_t events; epoll_data_t data; };
int epoll_create1(int flags);
int epoll_ctl(int epfd, int op, int fd, struct epoll_event *event);
int epoll_wait(int epfd, struct epoll_event *events, int maxevents, int timeout);
#endif
