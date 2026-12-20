// `ferrits:pty`: a pseudoterminal, and a child on the other end of it.
//
// What a terminal pane in a TUI needs and node has no surface for at all. The
// three pieces are a pty pair, a child whose controlling terminal is the far
// end of it, and a window size the child can be told about; everything above
// that -- parsing what the child writes back into cells -- is TypeScript, in
// `lib/@ferrits/tui/vt.ts`, for the same reason the widgets are.
//
// **`posix_openpt` and not `forkpty`.** `forkpty` is BSD, lives in `libutil`
// on glibc and would put `-lutil` on a link line this project keeps empty;
// the four POSIX calls it wraps are in libc everywhere and are what is used
// here instead.
//
// **The master is non-blocking and the reads carry.** A terminal's output
// arrives in whatever chunks the kernel hands over, so a UTF-8 character can
// be split across two of them. A string with half a character in it is not a
// string, so the tail bytes of an incomplete sequence are kept here and put in
// front of the next read. Doing that above would mean the boundary is visible
// in TypeScript, and a parser that got it wrong would drop a character rather
// than fail.
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/wait.h>
#include <termios.h>
#include <unistd.h>

// The fields are in **alphabetical order**, which is the layout the compiler
// gives the shape; `crates/ferrits/src/api/record.rs` writes them in the order a program
// enumerates them and `abi-check` compares the two.
typedef struct {
  double fd;
  double pid;
} TsRecPtySession;

// How many sessions carry a partial character between reads. A terminal
// multiplexer with more panes than this still works; it only loses the carry,
// which cannot happen because the table is keyed on the descriptor and a pane
// past the limit simply has none.
#define TSI_PTY_SLOTS 32
#define TSI_PTY_CHUNK 65536

typedef struct {
  int fd;
  unsigned char carry[4];
  int carried;
} TsiPtySlot;

static TsiPtySlot tsi_pty_slots[TSI_PTY_SLOTS];

static TsiPtySlot *tsi_pty_slot(int fd) {
  TsiPtySlot *free_slot = NULL;
  for (int i = 0; i < TSI_PTY_SLOTS; i++) {
    if (tsi_pty_slots[i].fd == fd) return &tsi_pty_slots[i];
    if (free_slot == NULL && tsi_pty_slots[i].fd == 0) free_slot = &tsi_pty_slots[i];
  }
  if (free_slot != NULL) {
    free_slot->fd = fd;
    free_slot->carried = 0;
  }
  return free_slot;
}

static void tsi_pty_release(int fd) {
  for (int i = 0; i < TSI_PTY_SLOTS; i++) {
    if (tsi_pty_slots[i].fd == fd) {
      tsi_pty_slots[i].fd = 0;
      tsi_pty_slots[i].carried = 0;
      return;
    }
  }
}

[[noreturn]] static void tsi_pty_fail(const char *what) {
  char msg[256];
  snprintf(msg, sizeof msg, "%s: %s", what, strerror(errno));
  tsi_throw_message(msg);
}

// How many bytes at the end of a buffer are the start of a character that has
// not all arrived. Zero for a buffer that ends on a boundary, which is the
// usual case and costs one load.
static int tsi_utf8_partial(const unsigned char *b, int len) {
  int back = len < 4 ? len : 4;
  for (int i = 1; i <= back; i++) {
    unsigned char c = b[len - i];
    if ((c & 0xc0) == 0x80) continue;  // a continuation byte, keep walking
    int need = (c & 0x80) == 0x00   ? 1
               : (c & 0xe0) == 0xc0 ? 2
               : (c & 0xf0) == 0xe0 ? 3
               : (c & 0xf8) == 0xf0 ? 4
                                    : 1;
    return need > i ? i : 0;
  }
  return 0;
}

void *ts_pty_open(TsString *cmd, TsArray *args, double rows, double cols,
                  TsString *term, const TsElemOps *ops) {
  (void)ops;
  int master = posix_openpt(O_RDWR | O_NOCTTY);
  if (master < 0) tsi_pty_fail("the pseudoterminal could not be opened");
  if (grantpt(master) != 0 || unlockpt(master) != 0) {
    int saved = errno;
    close(master);
    errno = saved;
    tsi_pty_fail("the pseudoterminal could not be unlocked");
  }
  const char *slave_name = ptsname(master);
  if (slave_name == NULL) {
    close(master);
    tsi_pty_fail("the pseudoterminal has no name");
  }
  char name[256];
  snprintf(name, sizeof name, "%s", slave_name);

  // The size before the fork, so the child's first read of it is the right
  // one: a shell that started at 80x24 and was told afterwards has already
  // drawn its prompt at the wrong width.
  struct winsize ws;
  memset(&ws, 0, sizeof ws);
  ws.ws_row = (unsigned short)(rows < 1 ? 24 : rows);
  ws.ws_col = (unsigned short)(cols < 1 ? 80 : cols);
  ioctl(master, TIOCSWINSZ, &ws);

  // Copies, because `execvp` takes `char *const []` and what `tsi_cstr`
  // answers belongs to a string this must not write through. The child never
  // returns to free them and the parent frees them below.
  int argc = args == NULL ? 0 : (int)args->len;
  char **argv = calloc((size_t)argc + 2, sizeof(char *));
  if (argv == NULL) {
    close(master);
    tsi_throw_message("out of memory opening a pseudoterminal");
  }
  argv[0] = strdup(tsi_cstr(cmd));
  for (int i = 0; i < argc; i++) {
    TsString *arg = NULL;
    memcpy(&arg, args->data + (size_t)i * sizeof arg, sizeof arg);
    argv[i + 1] = strdup(tsi_cstr(arg));
  }
  argv[argc + 1] = NULL;
  for (int i = 0; i <= argc; i++) {
    if (argv[i] != NULL) continue;
    for (int k = 0; k <= argc; k++) free(argv[k]);
    free(argv);
    close(master);
    tsi_throw_message("out of memory opening a pseudoterminal");
  }
  const char *term_name = term == NULL ? "xterm-256color" : tsi_cstr(term);

  pid_t pid = fork();
  if (pid < 0) {
    int saved = errno;
    for (int i = 0; i <= argc; i++) free(argv[i]);
    free(argv);
    close(master);
    errno = saved;
    tsi_pty_fail("a child could not be started");
  }
  if (pid == 0) {
    // A session of its own, so the slave can become a controlling terminal:
    // without this the child has the *parent's* terminal, and a job-control
    // shell in it would drive the screen the parent is drawing on.
    setsid();
    int slave = open(name, O_RDWR);
    if (slave < 0) _exit(127);
#ifdef TIOCSCTTY
    ioctl(slave, TIOCSCTTY, 0);
#endif
    dup2(slave, STDIN_FILENO);
    dup2(slave, STDOUT_FILENO);
    dup2(slave, STDERR_FILENO);
    if (slave > STDERR_FILENO) close(slave);
    close(master);
    setenv("TERM", term_name, 1);
    // A shell started this way is interactive and not a login shell, which is
    // what a terminal pane inside an editor is.
    execvp(argv[0], argv);
    _exit(127);
  }

  for (int i = 0; i <= argc; i++) free(argv[i]);
  free(argv);
  // Non-blocking, because the loop above this one is a render loop: it asks
  // what has arrived and draws, and a read that waited would stop the frames.
  int flags = fcntl(master, F_GETFL, 0);
  if (flags >= 0) fcntl(master, F_SETFL, flags | O_NONBLOCK);
  tsi_pty_slot(master);

  TsRecPtySession *r = ts_alloc((int64_t)sizeof(TsRecPtySession));
  r->fd = (double)master;
  r->pid = (double)pid;
  return r;
}

// Whatever has arrived, as a string, or the empty one.
//
// Empty means "nothing yet" and not "gone": a child that has exited is what
// `alive` answers, and conflating the two would make a quiet shell look dead.
TsString *ts_pty_read(double fd) {
  int d = (int)fd;
  if (d <= 0) return ts_str_new_lit("");
  TsiPtySlot *slot = tsi_pty_slot(d);
  unsigned char buf[TSI_PTY_CHUNK + 4];
  int head = 0;
  if (slot != NULL && slot->carried > 0) {
    memcpy(buf, slot->carry, (size_t)slot->carried);
    head = slot->carried;
    slot->carried = 0;
  }
  ssize_t got = read(d, buf + head, TSI_PTY_CHUNK);
  if (got < 0) {
    if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
      // Put the carry back rather than dropping it: nothing arrived, so the
      // partial character is still partial.
      if (slot != NULL && head > 0) {
        memcpy(slot->carry, buf, (size_t)head);
        slot->carried = head;
      }
      return ts_str_new_lit("");
    }
    // EIO is what a master reads when the child has closed the slave, which is
    // how a shell exiting arrives here. It is an end and not a failure.
    return ts_str_new_lit("");
  }
  int len = head + (int)got;
  if (len == 0) return ts_str_new_lit("");

  int partial = tsi_utf8_partial(buf, len);
  if (partial > 0 && slot != NULL) {
    memcpy(slot->carry, buf + len - partial, (size_t)partial);
    slot->carried = partial;
    len -= partial;
  }
  // A NUL in the stream would end the string early and lose everything after
  // it. Terminals send them as padding and mean nothing by them.
  int at = 0;
  for (int i = 0; i < len; i++) {
    if (buf[i] != 0) buf[at++] = buf[i];
  }
  buf[at] = 0;
  return ts_str_new_lit((const char *)buf);
}

// What a keystroke in the pane becomes. Answers the bytes taken, which is not
// always all of them: a child that is not reading fills its buffer, and a
// caller that ignored the answer would silently drop what it typed.
double ts_pty_write(double fd, TsString *data) {
  int d = (int)fd;
  if (d <= 0) return 0;
  const char *s = tsi_cstr(data);
  size_t len = strlen(s);
  size_t at = 0;
  while (at < len) {
    ssize_t put = write(d, s + at, len - at);
    if (put > 0) {
      at += (size_t)put;
      continue;
    }
    if (put < 0 && errno == EINTR) continue;
    break;
  }
  return (double)at;
}

// The child told its terminal changed size, which is `SIGWINCH` to it and is
// the only way a shell learns to redraw its prompt at a new width.
void ts_pty_resize(double fd, double rows, double cols) {
  int d = (int)fd;
  if (d <= 0) return;
  struct winsize ws;
  memset(&ws, 0, sizeof ws);
  ws.ws_row = (unsigned short)(rows < 1 ? 1 : rows);
  ws.ws_col = (unsigned short)(cols < 1 ? 1 : cols);
  ioctl(d, TIOCSWINSZ, &ws);
}

// Whether the child is still there, without waiting for it.
//
// `waitpid` with `WNOHANG` is also what reaps it: a child nobody waits for is
// a zombie for as long as the editor runs, and a pane opened and closed a
// hundred times would be a hundred of them.
int32_t ts_pty_alive(double pid) {
  pid_t p = (pid_t)pid;
  if (p <= 0) return 0;
  int status = 0;
  pid_t got = waitpid(p, &status, WNOHANG);
  if (got == 0) return 1;
  if (got < 0 && errno == EINTR) return 1;
  return 0;
}

void ts_pty_signal(double pid, double sig) {
  pid_t p = (pid_t)pid;
  if (p > 0) kill(p, (int)sig);
}

// The descriptor closed and the child asked to go, then reaped.
//
// `SIGHUP` and not `SIGKILL`: closing the master already sends the child a
// hangup on its terminal, and a shell that gets one runs its exit traps. What
// this adds is the case where the child ignored that.
void ts_pty_close(double fd, double pid) {
  int d = (int)fd;
  pid_t p = (pid_t)pid;
  if (d > 0) {
    tsi_pty_release(d);
    close(d);
  }
  if (p > 0) {
    kill(p, SIGHUP);
    int status = 0;
    waitpid(p, &status, WNOHANG);
  }
}
