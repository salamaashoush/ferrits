// Thin Tier-1 OS hardware syscall and dlopen shims for WebSerial, WebHID,
// WebMIDI (ALSA RawMIDI + ALSA Sequencer via dlopen), WebUSB (libusb-1.0
// via dlopen), and Web Bluetooth (BlueZ D-Bus via dlopen).
//
// All WebIDL classes, Promises, Streams, EventTarget dispatch, HID report
// descriptor parsing, MIDI framing, USB descriptor trees, and GATT UUID
// canonicalization live in TypeScript under `lib/@ferrits/hardware/`.

#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

#include "collections.h"
#include "media.h"
#include "text.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <unistd.h>

#ifdef __linux__
#include <linux/hidraw.h>
#endif

static void push_str(TsArray *arr, const char *text) {
  ts_store_ptr(ts_array_push_slot(arr), ts_str_new_lit(text ? text : ""));
}

#ifdef __linux__
static bool read_small_file(const char *path, char *buf, size_t cap) {
  int fd = open(path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) return false;
  ssize_t n = read(fd, buf, cap - 1);
  close(fd);
  if (n <= 0) return false;
  while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r' || buf[n - 1] == ' ')) n--;
  buf[n] = '\0';
  return true;
}
#endif

// ---- WebSerial (POSIX termios + Linux BOTHER arbitrary baud + PTY) ---------

typedef struct {
  int fd;
  bool closed;
} FdHandle;

static void fd_release(void *state) {
  FdHandle *h = state;
  if (!h) return;
  if (!h->closed && h->fd >= 0) {
    close(h->fd);
    h->fd = -1;
    h->closed = true;
  }
  free(h);
}

static speed_t baud_to_speed(int baud, bool *exact) {
  *exact = true;
  switch (baud) {
    case 50: return B50;
    case 75: return B75;
    case 110: return B110;
    case 134: return B134;
    case 150: return B150;
    case 200: return B200;
    case 300: return B300;
    case 600: return B600;
    case 1200: return B1200;
    case 1800: return B1800;
    case 2400: return B2400;
    case 4800: return B4800;
    case 9600: return B9600;
    case 19200: return B19200;
    case 38400: return B38400;
    case 57600: return B57600;
    case 115200: return B115200;
    case 230400: return B230400;
#ifdef B460800
    case 460800: return B460800;
#endif
#ifdef B500000
    case 500000: return B500000;
#endif
#ifdef B921600
    case 921600: return B921600;
#endif
#ifdef B1000000
    case 1000000: return B1000000;
#endif
#ifdef B1500000
    case 1500000: return B1500000;
#endif
#ifdef B2000000
    case 2000000: return B2000000;
#endif
    default:
      *exact = false;
      return B115200;
  }
}

#ifdef __linux__
// Linux `struct termios2` + `TCGETS2`/`TCSETS2` for arbitrary baud rates
// (e.g. 31250 MIDI, 74880 ESP8266, 250000 DMX512) without header conflicts
// against `<termios.h>`.
typedef struct {
  uint32_t c_iflag;
  uint32_t c_oflag;
  uint32_t c_cflag;
  uint32_t c_lflag;
  uint8_t c_line;
  uint8_t c_cc[19];
  uint32_t c_ispeed;
  uint32_t c_ospeed;
} TsLinuxTermios2;

#define TS_TCGETS2 _IOR('T', 0x2A, TsLinuxTermios2)
#define TS_TCSETS2 _IOW('T', 0x2B, TsLinuxTermios2)
#define TS_BOTHER 0010000u
#define TS_CBAUD 0010017u

static void try_set_custom_baud(int fd, uint32_t baud) {
  TsLinuxTermios2 tio2;
  memset(&tio2, 0, sizeof tio2);
  if (ioctl(fd, TS_TCGETS2, &tio2) != 0) return;
  tio2.c_cflag &= ~TS_CBAUD;
  tio2.c_cflag |= TS_BOTHER;
  tio2.c_ispeed = baud;
  tio2.c_ospeed = baud;
  (void)ioctl(fd, TS_TCSETS2, &tio2);
}
#endif

TsArray *ts_hw_serial_list(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  DIR *dir = opendir("/dev");
  if (!dir) return out;
  struct dirent *ent;
  while ((ent = readdir(dir)) != NULL) {
    const char *name = ent->d_name;
    bool match = false;
#ifdef __APPLE__
    match = strncmp(name, "cu.", 3) == 0;
#else
    match = strncmp(name, "ttyUSB", 6) == 0 || strncmp(name, "ttyACM", 6) == 0
        || strncmp(name, "rfcomm", 6) == 0;
#endif
    if (!match) continue;
    char vid[32] = "", pid[32] = "";
#ifdef __linux__
    char sys_path[512];
    snprintf(sys_path, sizeof sys_path, "/sys/class/tty/%s/device/../idVendor", name);
    if (!read_small_file(sys_path, vid, sizeof vid)) {
      snprintf(sys_path, sizeof sys_path, "/sys/class/tty/%s/device/../../idVendor", name);
      read_small_file(sys_path, vid, sizeof vid);
    }
    snprintf(sys_path, sizeof sys_path, "/sys/class/tty/%s/device/../idProduct", name);
    if (!read_small_file(sys_path, pid, sizeof pid)) {
      snprintf(sys_path, sizeof sys_path, "/sys/class/tty/%s/device/../../idProduct", name);
      read_small_file(sys_path, pid, sizeof pid);
    }
#endif
    char line[512];
    snprintf(line, sizeof line, "/dev/%s\t%s\t%s", name, vid, pid);
    push_str(out, line);
  }
  closedir(dir);
  return out;
}

TsMediaValue *ts_hw_serial_open(TsString *path_str, double baud, double data_bits,
    double stop_bits, double parity, double flow_control) {
  const char *path = tsi_cstr(path_str);
  int fd = open(path, O_RDWR | O_NOCTTY | O_NONBLOCK | O_CLOEXEC);
  if (fd < 0) return tsi_null;
  struct termios tio;
  if (tcgetattr(fd, &tio) == 0) {
    cfmakeraw(&tio);
    bool exact = false;
    speed_t spd = baud_to_speed((int)baud, &exact);
    cfsetispeed(&tio, spd);
    cfsetospeed(&tio, spd);
    tio.c_cflag &= ~(tcflag_t)(CSIZE | CSTOPB | PARENB | PARODD);
    tio.c_cflag |= (data_bits == 7) ? CS7 : CS8;
    if (stop_bits == 2) tio.c_cflag |= CSTOPB;
    if ((int)parity == 1) tio.c_cflag |= PARENB;
    else if ((int)parity == 2) tio.c_cflag |= (PARENB | PARODD);
#ifdef CRTSCTS
    if ((int)flow_control == 1) tio.c_cflag |= CRTSCTS;
    else tio.c_cflag &= ~(tcflag_t)CRTSCTS;
#else
    (void)flow_control;
#endif
    tio.c_cflag |= (CLOCAL | CREAD);
    tio.c_cc[VMIN] = 0;
    tio.c_cc[VTIME] = 0;
    tcsetattr(fd, TCSANOW, &tio);
#ifdef __linux__
    if (!exact && baud >= 50 && baud <= 4000000) {
      try_set_custom_baud(fd, (uint32_t)baud);
    }
#endif
  }
  FdHandle *h = calloc(1, sizeof *h);
  if (!h) {
    close(fd);
    return tsi_null;
  }
  h->fd = fd;
  return tsi_media_value(h, fd_release);
}

TsMediaValue *ts_hw_serial_pty_open(TsArray *out_paths) {
  int master = posix_openpt(O_RDWR | O_NOCTTY | O_NONBLOCK | O_CLOEXEC);
  if (master < 0) return tsi_null;
  if (grantpt(master) != 0 || unlockpt(master) != 0) {
    close(master);
    return tsi_null;
  }
  const char *slave = ptsname(master);
  if (!slave) {
    close(master);
    return tsi_null;
  }
  struct termios tio;
  if (tcgetattr(master, &tio) == 0) {
    cfmakeraw(&tio);
    tcsetattr(master, TCSANOW, &tio);
  }
  if (out_paths) push_str(out_paths, slave);
  FdHandle *h = calloc(1, sizeof *h);
  if (!h) {
    close(master);
    return tsi_null;
  }
  h->fd = master;
  return tsi_media_value(h, fd_release);
}

double ts_hw_serial_read(TsMediaValue *handle, TsArray *out) {
  if (!handle || (void *)handle == tsi_null || !out) return -1;
  tsi_view_validate(out);
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0) return -1;
  if (out->len <= 0) return 0;
  ssize_t n = read(h->fd, out->data, (size_t)out->len);
  if (n < 0) return (errno == EAGAIN || errno == EWOULDBLOCK) ? 0 : -1;
  return (double)n;
}

double ts_hw_serial_write(TsMediaValue *handle, TsArray *data) {
  if (!handle || (void *)handle == tsi_null || !data) return -1;
  tsi_view_validate(data);
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0) return -1;
  if (data->len <= 0) return 0;
  ssize_t n = write(h->fd, data->data, (size_t)data->len);
  if (n < 0) return (errno == EAGAIN || errno == EWOULDBLOCK) ? 0 : -1;
  return (double)n;
}

int32_t ts_hw_serial_signals_set(TsMediaValue *handle, double mask_d, double values_d) {
  if (!handle || (void *)handle == tsi_null) return 0;
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0) return 0;
  int mask = (int)mask_d, vals = (int)values_d;
  if (mask & 4) {
    if (vals & 4) tcsendbreak(h->fd, 0);
  }
  if (mask & 3) {
    int status = 0;
    if (ioctl(h->fd, TIOCMGET, &status) != 0) return 1;
    if (mask & 1) {
      if (vals & 1) status |= TIOCM_DTR;
      else status &= ~TIOCM_DTR;
    }
    if (mask & 2) {
      if (vals & 2) status |= TIOCM_RTS;
      else status &= ~TIOCM_RTS;
    }
    (void)ioctl(h->fd, TIOCMSET, &status);
  }
  return 1;
}

double ts_hw_serial_signals_get(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null) return 0;
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0) return 0;
  int status = 0;
  if (ioctl(h->fd, TIOCMGET, &status) != 0) return 0;
  int out = 0;
  if (status & TIOCM_CTS) out |= 1;
  if (status & TIOCM_DSR) out |= 2;
  if (status & TIOCM_CAR) out |= 4;
  if (status & TIOCM_RNG) out |= 8;
  return (double)out;
}

void ts_hw_serial_close(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null) return;
  FdHandle *h = handle->state;
  if (!h || h->closed) return;
  h->closed = true;
  if (h->fd >= 0) close(h->fd);
  h->fd = -1;
}

// ---- WebHID (Linux hidraw + pre-open sysfs report_descriptor) --------------

TsArray *ts_hw_hid_list(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
#ifdef __linux__
  DIR *dir = opendir("/sys/class/hidraw");
  if (!dir) return out;
  struct dirent *ent;
  while ((ent = readdir(dir)) != NULL) {
    if (strncmp(ent->d_name, "hidraw", 6) != 0) continue;
    char uevent_path[512];
    snprintf(uevent_path, sizeof uevent_path, "/sys/class/hidraw/%s/device/uevent", ent->d_name);
    char buf[2048];
    unsigned vid = 0, pid = 0;
    char name[256] = "";
    if (read_small_file(uevent_path, buf, sizeof buf)) {
      char *save = NULL;
      for (char *line = strtok_r(buf, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
        if (strncmp(line, "HID_ID=", 7) == 0) {
          unsigned bus = 0;
          (void)sscanf(line + 7, "%x:%x:%x", &bus, &vid, &pid);
        } else if (strncmp(line, "HID_NAME=", 9) == 0) {
          snprintf(name, sizeof name, "%s", line + 9);
        }
      }
    }
    char row[512];
    snprintf(row, sizeof row, "/dev/%s\t%u\t%u\t%s", ent->d_name, vid, pid, name);
    push_str(out, row);
  }
  closedir(dir);
#endif
  return out;
}

TsArray *ts_hw_hid_sysfs_descriptor(TsString *path_str) {
#ifdef __linux__
  const char *path = tsi_cstr(path_str);
  const char *base = strrchr(path, '/');
  base = base ? base + 1 : path;
  if (strncmp(base, "hidraw", 6) != 0) return ts_array_new(1, 0, NULL);
  char sys_path[512];
  snprintf(sys_path, sizeof sys_path, "/sys/class/hidraw/%s/device/report_descriptor", base);
  int fd = open(sys_path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) return ts_array_new(1, 0, NULL);
  uint8_t buf[HID_MAX_DESCRIPTOR_SIZE];
  ssize_t n = read(fd, buf, sizeof buf);
  close(fd);
  if (n <= 0) return ts_array_new(1, 0, NULL);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  memcpy(out->data, buf, (size_t)n);
  return out;
#else
  (void)path_str;
  return ts_array_new(1, 0, NULL);
#endif
}

TsMediaValue *ts_hw_hid_open(TsString *path_str) {
#ifdef __linux__
  const char *path = tsi_cstr(path_str);
  int fd = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
  if (fd < 0) fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
  if (fd < 0) return tsi_null;
  FdHandle *h = calloc(1, sizeof *h);
  if (!h) {
    close(fd);
    return tsi_null;
  }
  h->fd = fd;
  return tsi_media_value(h, fd_release);
#else
  (void)path_str;
  return tsi_null;
#endif
}

TsArray *ts_hw_hid_descriptor(TsMediaValue *handle) {
#ifdef __linux__
  if (!handle || (void *)handle == tsi_null) return ts_array_new(1, 0, NULL);
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0) return ts_array_new(1, 0, NULL);
  int desc_size = 0;
  if (ioctl(h->fd, HIDIOCGRDESCSIZE, &desc_size) < 0 || desc_size <= 0
      || desc_size > HID_MAX_DESCRIPTOR_SIZE) {
    return ts_array_new(1, 0, NULL);
  }
  struct hidraw_report_descriptor desc;
  memset(&desc, 0, sizeof desc);
  desc.size = (unsigned)desc_size;
  if (ioctl(h->fd, HIDIOCGRDESC, &desc) < 0) return ts_array_new(1, 0, NULL);
  TsArray *out = ts_array_new(1, (int64_t)desc.size, NULL);
  if (desc.size > 0) memcpy(out->data, desc.value, desc.size);
  return out;
#else
  (void)handle;
  return ts_array_new(1, 0, NULL);
#endif
}

int32_t ts_hw_hid_feature_send(TsMediaValue *handle, TsArray *data) {
#ifdef __linux__
  if (!handle || (void *)handle == tsi_null || !data) return 0;
  tsi_view_validate(data);
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0 || data->len <= 0) return 0;
  return ioctl(h->fd, HIDIOCSFEATURE((size_t)data->len), data->data) >= 0 ? 1 : 0;
#else
  (void)handle; (void)data;
  return 0;
#endif
}

double ts_hw_hid_feature_recv(TsMediaValue *handle, double report_id, TsArray *out) {
#ifdef __linux__
  if (!handle || (void *)handle == tsi_null || !out) return -1;
  tsi_view_validate(out);
  FdHandle *h = handle->state;
  if (!h || h->closed || h->fd < 0 || out->len <= 0) return -1;
  ((uint8_t *)out->data)[0] = (uint8_t)report_id;
  int n = ioctl(h->fd, HIDIOCGFEATURE((size_t)out->len), out->data);
  return n < 0 ? -1 : (double)n;
#else
  (void)handle; (void)report_id; (void)out;
  return -1;
#endif
}

// ---- WebMIDI (ALSA RawMIDI + ALSA Sequencer via dlopen("libasound.so.2")) --

typedef struct {
  void *lib;
  int (*card_next)(int *card);
  int (*ctl_open)(void **ctl, const char *name, int mode);
  int (*ctl_close)(void *ctl);
  int (*ctl_rawmidi_next_device)(void *ctl, int *device);
  size_t (*rawmidi_info_sizeof)(void);
  void (*rawmidi_info_set_device)(void *info, unsigned val);
  void (*rawmidi_info_set_stream)(void *info, int stream);
  void (*rawmidi_info_set_subdevice)(void *info, unsigned val);
  int (*ctl_rawmidi_info)(void *ctl, void *info);
  unsigned (*rawmidi_info_get_subdevices_count)(const void *info);
  const char *(*rawmidi_info_get_name)(const void *info);
  const char *(*rawmidi_info_get_subdevice_name)(const void *info);
  int (*rawmidi_open)(void **in, void **out, const char *name, int mode);
  int (*rawmidi_close)(void *rmidi);
  ssize_t (*rawmidi_read)(void *rmidi, void *buf, size_t bytes);
  ssize_t (*rawmidi_write)(void *rmidi, const void *buf, size_t bytes);
  // ALSA Sequencer (software / PipeWire / DAW MIDI ports)
  int (*seq_open)(void **seq, const char *name, int streams, int mode);
  int (*seq_close)(void *seq);
  size_t (*seq_client_info_sizeof)(void);
  void (*seq_client_info_set_client)(void *info, int client);
  int (*seq_client_info_get_client)(const void *info);
  const char *(*seq_client_info_get_name)(const void *info);
  int (*seq_query_next_client)(void *seq, void *info);
  size_t (*seq_port_info_sizeof)(void);
  void (*seq_port_info_set_client)(void *info, int client);
  void (*seq_port_info_set_port)(void *info, int port);
  int (*seq_port_info_get_port)(const void *info);
  const char *(*seq_port_info_get_name)(const void *info);
  unsigned int (*seq_port_info_get_capability)(const void *info);
  int (*seq_query_next_port)(void *seq, void *info);
  int (*seq_create_simple_port)(void *seq, const char *name, unsigned int caps, unsigned int type);
  int (*seq_connect_from)(void *seq, int my_port, int src_client, int src_port);
  int (*seq_connect_to)(void *seq, int my_port, int dest_client, int dest_port);
  int (*seq_event_input)(void *seq, void **ev);
  int (*seq_event_input_pending)(void *seq, int fetch_sequencer);
  int (*seq_event_output_direct)(void *seq, void *ev);
  int (*midi_event_new)(size_t bufsize, void **rdev);
  void (*midi_event_free)(void *dev);
  long (*midi_event_encode)(void *dev, const unsigned char *buf, long count, void *ev);
  long (*midi_event_decode)(void *dev, unsigned char *buf, long count, const void *ev);
  bool tried;
  bool ok;
  bool has_seq;
} AlsaApi;

static AlsaApi alsa;

static bool load_alsa(void) {
  if (alsa.tried) return alsa.ok;
  alsa.tried = true;
  alsa.lib = dlopen("libasound.so.2", RTLD_LAZY | RTLD_LOCAL);
  if (!alsa.lib) return false;
#define LOAD(f, sym) do { *(void **)(&alsa.f) = dlsym(alsa.lib, sym); if (!alsa.f) return false; } while (0)
  LOAD(card_next, "snd_card_next");
  LOAD(ctl_open, "snd_ctl_open");
  LOAD(ctl_close, "snd_ctl_close");
  LOAD(ctl_rawmidi_next_device, "snd_ctl_rawmidi_next_device");
  LOAD(rawmidi_info_sizeof, "snd_rawmidi_info_sizeof");
  LOAD(rawmidi_info_set_device, "snd_rawmidi_info_set_device");
  LOAD(rawmidi_info_set_stream, "snd_rawmidi_info_set_stream");
  LOAD(rawmidi_info_set_subdevice, "snd_rawmidi_info_set_subdevice");
  LOAD(ctl_rawmidi_info, "snd_ctl_rawmidi_info");
  LOAD(rawmidi_info_get_subdevices_count, "snd_rawmidi_info_get_subdevices_count");
  LOAD(rawmidi_info_get_name, "snd_rawmidi_info_get_name");
  LOAD(rawmidi_info_get_subdevice_name, "snd_rawmidi_info_get_subdevice_name");
  LOAD(rawmidi_open, "snd_rawmidi_open");
  LOAD(rawmidi_close, "snd_rawmidi_close");
  LOAD(rawmidi_read, "snd_rawmidi_read");
  LOAD(rawmidi_write, "snd_rawmidi_write");
#undef LOAD
  alsa.ok = true;
#define LOAD_OPT(f, sym) (*(void **)(&alsa.f) = dlsym(alsa.lib, sym))
  if (LOAD_OPT(seq_open, "snd_seq_open")
      && LOAD_OPT(seq_close, "snd_seq_close")
      && LOAD_OPT(seq_client_info_sizeof, "snd_seq_client_info_sizeof")
      && LOAD_OPT(seq_client_info_set_client, "snd_seq_client_info_set_client")
      && LOAD_OPT(seq_client_info_get_client, "snd_seq_client_info_get_client")
      && LOAD_OPT(seq_client_info_get_name, "snd_seq_client_info_get_name")
      && LOAD_OPT(seq_query_next_client, "snd_seq_query_next_client")
      && LOAD_OPT(seq_port_info_sizeof, "snd_seq_port_info_sizeof")
      && LOAD_OPT(seq_port_info_set_client, "snd_seq_port_info_set_client")
      && LOAD_OPT(seq_port_info_set_port, "snd_seq_port_info_set_port")
      && LOAD_OPT(seq_port_info_get_port, "snd_seq_port_info_get_port")
      && LOAD_OPT(seq_port_info_get_name, "snd_seq_port_info_get_name")
      && LOAD_OPT(seq_port_info_get_capability, "snd_seq_port_info_get_capability")
      && LOAD_OPT(seq_query_next_port, "snd_seq_query_next_port")
      && LOAD_OPT(seq_create_simple_port, "snd_seq_create_simple_port")
      && LOAD_OPT(seq_connect_from, "snd_seq_connect_from")
      && LOAD_OPT(seq_connect_to, "snd_seq_connect_to")
      && LOAD_OPT(seq_event_input, "snd_seq_event_input")
      && LOAD_OPT(seq_event_input_pending, "snd_seq_event_input_pending")
      && LOAD_OPT(seq_event_output_direct, "snd_seq_event_output_direct")
      && LOAD_OPT(midi_event_new, "snd_midi_event_new")
      && LOAD_OPT(midi_event_free, "snd_midi_event_free")
      && LOAD_OPT(midi_event_encode, "snd_midi_event_encode")
      && LOAD_OPT(midi_event_decode, "snd_midi_event_decode")) {
    alsa.has_seq = true;
  }
#undef LOAD_OPT
  return true;
}

TsArray *ts_hw_midi_list(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  if (!load_alsa()) return out;
  // 1. Hardware RawMIDI cards
  void *info = calloc(1, alsa.rawmidi_info_sizeof());
  if (info) {
    int card = -1;
    while (alsa.card_next(&card) >= 0 && card >= 0) {
      char ctl_name[32];
      snprintf(ctl_name, sizeof ctl_name, "hw:%d", card);
      void *ctl = NULL;
      if (alsa.ctl_open(&ctl, ctl_name, 0) < 0) continue;
      int dev = -1;
      while (alsa.ctl_rawmidi_next_device(ctl, &dev) >= 0 && dev >= 0) {
        for (int stream = 0; stream <= 1; stream++) {
          alsa.rawmidi_info_set_device(info, (unsigned)dev);
          alsa.rawmidi_info_set_stream(info, stream);
          alsa.rawmidi_info_set_subdevice(info, 0);
          if (alsa.ctl_rawmidi_info(ctl, info) < 0) continue;
          unsigned subs = alsa.rawmidi_info_get_subdevices_count(info);
          for (unsigned s = 0; s < subs; s++) {
            alsa.rawmidi_info_set_subdevice(info, s);
            if (alsa.ctl_rawmidi_info(ctl, info) < 0) continue;
            const char *sub_name = alsa.rawmidi_info_get_subdevice_name(info);
            const char *dev_name = alsa.rawmidi_info_get_name(info);
            const char *label = (sub_name && sub_name[0]) ? sub_name : (dev_name ? dev_name : "");
            char row[512];
            snprintf(row, sizeof row, "%s\thw:%d,%d,%u\t%s\tALSA",
                stream == 1 ? "input" : "output", card, dev, s, label);
            push_str(out, row);
          }
        }
      }
      alsa.ctl_close(ctl);
    }
    free(info);
  }
  // 2. ALSA Sequencer ports (software synths, PipeWire MIDI, DAWs, Midi Through)
  if (alsa.has_seq) {
    void *seq = NULL;
    // SND_SEQ_OPEN_DUPLEX = 3, SND_SEQ_NONBLOCK = 1
    if (alsa.seq_open(&seq, "default", 3, 1) >= 0 && seq) {
      void *cinfo = calloc(1, alsa.seq_client_info_sizeof());
      void *pinfo = calloc(1, alsa.seq_port_info_sizeof());
      if (cinfo && pinfo) {
        alsa.seq_client_info_set_client(cinfo, -1);
        while (alsa.seq_query_next_client(seq, cinfo) >= 0) {
          int client = alsa.seq_client_info_get_client(cinfo);
          if (client == 0) continue; // skip System client
          const char *cname = alsa.seq_client_info_get_name(cinfo);
          alsa.seq_port_info_set_client(pinfo, client);
          alsa.seq_port_info_set_port(pinfo, -1);
          while (alsa.seq_query_next_port(seq, pinfo) >= 0) {
            int port = alsa.seq_port_info_get_port(pinfo);
            unsigned caps = alsa.seq_port_info_get_capability(pinfo);
            const char *pname = alsa.seq_port_info_get_name(pinfo);
            // READ|SUBS_READ = 0x21 (can receive from it -> MIDIInput)
            if ((caps & 0x21u) == 0x21u) {
              char row[512];
              snprintf(row, sizeof row, "input\tseq:%d:%d\t%s\t%s",
                  client, port, pname ? pname : "", cname ? cname : "ALSA-Seq");
              push_str(out, row);
            }
            // WRITE|SUBS_WRITE = 0x42 (can send to it -> MIDIOutput)
            if ((caps & 0x42u) == 0x42u) {
              char row[512];
              snprintf(row, sizeof row, "output\tseq:%d:%d\t%s\t%s",
                  client, port, pname ? pname : "", cname ? cname : "ALSA-Seq");
              push_str(out, row);
            }
          }
        }
      }
      free(cinfo);
      free(pinfo);
      alsa.seq_close(seq);
    }
  }
  return out;
}

typedef struct {
  bool is_seq;
  void *rmidi;
  void *seq;
  void *codec;
  int my_port;
  int peer_client;
  int peer_port;
  bool closed;
} MidiHandle;

static void midi_release(void *state) {
  MidiHandle *h = state;
  if (!h) return;
  if (!h->closed && alsa.ok) {
    h->closed = true;
    if (h->is_seq) {
      if (h->codec) alsa.midi_event_free(h->codec);
      if (h->seq) alsa.seq_close(h->seq);
    } else if (h->rmidi) {
      alsa.rawmidi_close(h->rmidi);
    }
  }
  free(h);
}

// Subset of `snd_seq_event_t` header (Linux ALSA ABI: 28 bytes on x86_64/arm64)
typedef struct {
  uint8_t type;
  uint8_t flags;
  uint8_t tag;
  uint8_t queue;
  uint32_t time_sec;
  uint32_t time_nsec;
  uint8_t src_client;
  uint8_t src_port;
  uint8_t dst_client;
  uint8_t dst_port;
  uint8_t data[16];
} TsSeqEvent;

TsMediaValue *ts_hw_midi_open(TsString *id_str, int32_t is_output) {
  if (!load_alsa()) return tsi_null;
  const char *name = tsi_cstr(id_str);
  if (strncmp(name, "seq:", 4) == 0 && alsa.has_seq) {
    int client = 0, port = 0;
    if (sscanf(name + 4, "%d:%d", &client, &port) != 2) return tsi_null;
    void *seq = NULL;
    if (alsa.seq_open(&seq, "default", is_output ? 1 : 2, 1) < 0 || !seq) return tsi_null;
    unsigned caps = is_output ? 0x21u : 0x42u;
    int my_port = alsa.seq_create_simple_port(seq, "ferrits", caps, 0x02u /* MIDI_GENERIC */);
    if (my_port < 0) {
      alsa.seq_close(seq);
      return tsi_null;
    }
    int rc = is_output ? alsa.seq_connect_to(seq, my_port, client, port)
                       : alsa.seq_connect_from(seq, my_port, client, port);
    void *codec = NULL;
    if (rc < 0 || alsa.midi_event_new(4096, &codec) < 0 || !codec) {
      if (codec) alsa.midi_event_free(codec);
      alsa.seq_close(seq);
      return tsi_null;
    }
    MidiHandle *h = calloc(1, sizeof *h);
    if (!h) {
      alsa.midi_event_free(codec);
      alsa.seq_close(seq);
      return tsi_null;
    }
    h->is_seq = true;
    h->seq = seq;
    h->codec = codec;
    h->my_port = my_port;
    h->peer_client = client;
    h->peer_port = port;
    return tsi_media_value(h, midi_release);
  }
  void *handle = NULL;
  int rc = is_output ? alsa.rawmidi_open(NULL, &handle, name, 2)
                     : alsa.rawmidi_open(&handle, NULL, name, 2);
  if (rc < 0 || !handle) return tsi_null;
  MidiHandle *h = calloc(1, sizeof *h);
  if (!h) {
    alsa.rawmidi_close(handle);
    return tsi_null;
  }
  h->rmidi = handle;
  return tsi_media_value(h, midi_release);
}

double ts_hw_midi_read(TsMediaValue *handle, TsArray *out) {
  if (!handle || (void *)handle == tsi_null || !out || !alsa.ok) return -1;
  tsi_view_validate(out);
  MidiHandle *h = handle->state;
  if (!h || h->closed) return -1;
  if (out->len <= 0) return 0;
  if (h->is_seq) {
    if (!h->seq || !h->codec) return -1;
    if (alsa.seq_event_input_pending(h->seq, 1) <= 0) return 0;
    void *ev = NULL;
    if (alsa.seq_event_input(h->seq, &ev) < 0 || !ev) return 0;
    long n = alsa.midi_event_decode(h->codec, (unsigned char *)out->data, (long)out->len, ev);
    return n > 0 ? (double)n : 0;
  }
  if (!h->rmidi) return -1;
  ssize_t n = alsa.rawmidi_read(h->rmidi, out->data, (size_t)out->len);
  if (n < 0) return (n == -EAGAIN || n == -EWOULDBLOCK) ? 0 : -1;
  return (double)n;
}

double ts_hw_midi_write(TsMediaValue *handle, TsArray *data) {
  if (!handle || (void *)handle == tsi_null || !data || !alsa.ok) return -1;
  tsi_view_validate(data);
  MidiHandle *h = handle->state;
  if (!h || h->closed) return -1;
  if (data->len <= 0) return 0;
  if (h->is_seq) {
    if (!h->seq || !h->codec) return -1;
    TsSeqEvent ev;
    memset(&ev, 0, sizeof ev);
    ev.queue = 253; // SND_SEQ_QUEUE_DIRECT
    ev.src_port = (uint8_t)h->my_port;
    ev.dst_client = (uint8_t)h->peer_client;
    ev.dst_port = (uint8_t)h->peer_port;
    long enc = alsa.midi_event_encode(h->codec, (const unsigned char *)data->data, (long)data->len, &ev);
    if (enc <= 0) return 0;
    if (ev.type != 255 /* SND_SEQ_EVENT_NONE */) {
      if (alsa.seq_event_output_direct(h->seq, &ev) < 0) return -1;
    }
    return (double)enc;
  }
  if (!h->rmidi) return -1;
  ssize_t n = alsa.rawmidi_write(h->rmidi, data->data, (size_t)data->len);
  return n < 0 ? -1 : (double)n;
}

void ts_hw_midi_close(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null || !alsa.ok) return;
  MidiHandle *h = handle->state;
  if (!h || h->closed) return;
  h->closed = true;
  if (h->is_seq) {
    if (h->codec) alsa.midi_event_free(h->codec);
    if (h->seq) alsa.seq_close(h->seq);
    h->codec = NULL;
    h->seq = NULL;
  } else if (h->rmidi) {
    alsa.rawmidi_close(h->rmidi);
    h->rmidi = NULL;
  }
}

// ---- WebUSB (libusb-1.0 via dlopen("libusb-1.0.so.0")) ---------------------

typedef struct {
  uint8_t bLength;
  uint8_t bDescriptorType;
  uint16_t bcdUSB;
  uint8_t bDeviceClass;
  uint8_t bDeviceSubClass;
  uint8_t bDeviceProtocol;
  uint8_t bMaxPacketSize0;
  uint16_t idVendor;
  uint16_t idProduct;
  uint16_t bcdDevice;
  uint8_t iManufacturer;
  uint8_t iProduct;
  uint8_t iSerialNumber;
  uint8_t bNumConfigurations;
} UsbDeviceDesc;

typedef struct {
  uint8_t bLength;
  uint8_t bDescriptorType;
  uint8_t bEndpointAddress;
  uint8_t bmAttributes;
  uint16_t wMaxPacketSize;
  uint8_t bInterval;
  uint8_t bRefresh;
  uint8_t bSynchAddress;
  const unsigned char *extra;
  int extra_length;
} UsbEndpointDesc;

typedef struct {
  uint8_t bLength;
  uint8_t bDescriptorType;
  uint8_t bInterfaceNumber;
  uint8_t bAlternateSetting;
  uint8_t bNumEndpoints;
  uint8_t bInterfaceClass;
  uint8_t bInterfaceSubClass;
  uint8_t bInterfaceProtocol;
  uint8_t iInterface;
  const UsbEndpointDesc *endpoint;
  const unsigned char *extra;
  int extra_length;
} UsbInterfaceDesc;

typedef struct {
  const UsbInterfaceDesc *altsetting;
  int num_altsetting;
} UsbInterface;

typedef struct {
  uint8_t bLength;
  uint8_t bDescriptorType;
  uint16_t wTotalLength;
  uint8_t bNumInterfaces;
  uint8_t bConfigurationValue;
  uint8_t iConfiguration;
  uint8_t bmAttributes;
  uint8_t MaxPower;
  const UsbInterface *interface;
  const unsigned char *extra;
  int extra_length;
} UsbConfigDesc;

typedef struct {
  void *lib;
  void *ctx;
  int (*init)(void **ctx);
  ssize_t (*get_device_list)(void *ctx, void ***list);
  void (*free_device_list)(void **list, int unref);
  uint8_t (*get_bus_number)(void *dev);
  uint8_t (*get_device_address)(void *dev);
  int (*get_device_descriptor)(void *dev, UsbDeviceDesc *desc);
  int (*get_config_descriptor)(void *dev, uint8_t config_index, UsbConfigDesc **config);
  void (*free_config_descriptor)(UsbConfigDesc *config);
  int (*open)(void *dev, void **handle);
  void (*close)(void *handle);
  int (*set_auto_detach_kernel_driver)(void *handle, int enable);
  int (*get_string_descriptor_ascii)(void *handle, uint8_t idx, unsigned char *data, int length);
  int (*set_configuration)(void *handle, int config);
  int (*claim_interface)(void *handle, int iface);
  int (*release_interface)(void *handle, int iface);
  int (*set_interface_alt_setting)(void *handle, int iface, int alt);
  int (*clear_halt)(void *handle, unsigned char ep);
  int (*reset_device)(void *handle);
  int (*control_transfer)(void *handle, uint8_t req_type, uint8_t req, uint16_t val, uint16_t idx,
      unsigned char *data, uint16_t len, unsigned int timeout);
  int (*bulk_transfer)(void *handle, unsigned char ep, unsigned char *data, int len,
      int *transferred, unsigned int timeout);
  int (*interrupt_transfer)(void *handle, unsigned char ep, unsigned char *data, int len,
      int *transferred, unsigned int timeout);
  bool tried;
  bool ok;
} LibusbApi;

static LibusbApi usb_api;

static bool load_libusb(void) {
  if (usb_api.tried) return usb_api.ok;
  usb_api.tried = true;
  usb_api.lib = dlopen("libusb-1.0.so.0", RTLD_LAZY | RTLD_LOCAL);
  if (!usb_api.lib) usb_api.lib = dlopen("libusb-1.0.dylib", RTLD_LAZY | RTLD_LOCAL);
  if (!usb_api.lib) return false;
#define LOAD(f, sym) do { *(void **)(&usb_api.f) = dlsym(usb_api.lib, sym); if (!usb_api.f) return false; } while (0)
  LOAD(init, "libusb_init");
  LOAD(get_device_list, "libusb_get_device_list");
  LOAD(free_device_list, "libusb_free_device_list");
  LOAD(get_bus_number, "libusb_get_bus_number");
  LOAD(get_device_address, "libusb_get_device_address");
  LOAD(get_device_descriptor, "libusb_get_device_descriptor");
  LOAD(get_config_descriptor, "libusb_get_config_descriptor");
  LOAD(free_config_descriptor, "libusb_free_config_descriptor");
  LOAD(open, "libusb_open");
  LOAD(close, "libusb_close");
  LOAD(get_string_descriptor_ascii, "libusb_get_string_descriptor_ascii");
  LOAD(set_configuration, "libusb_set_configuration");
  LOAD(claim_interface, "libusb_claim_interface");
  LOAD(release_interface, "libusb_release_interface");
  LOAD(set_interface_alt_setting, "libusb_set_interface_alt_setting");
  LOAD(clear_halt, "libusb_clear_halt");
  LOAD(reset_device, "libusb_reset_device");
  LOAD(control_transfer, "libusb_control_transfer");
  LOAD(bulk_transfer, "libusb_bulk_transfer");
  LOAD(interrupt_transfer, "libusb_interrupt_transfer");
#undef LOAD
  *(void **)(&usb_api.set_auto_detach_kernel_driver) = dlsym(usb_api.lib, "libusb_set_auto_detach_kernel_driver");
  if (usb_api.init(&usb_api.ctx) != 0) return false;
  usb_api.ok = true;
  return true;
}

TsArray *ts_hw_usb_list(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  if (!load_libusb()) return out;
  void **list = NULL;
  ssize_t cnt = usb_api.get_device_list(usb_api.ctx, &list);
  if (cnt < 0 || !list) return out;
  for (ssize_t i = 0; i < cnt; i++) {
    UsbDeviceDesc d;
    if (usb_api.get_device_descriptor(list[i], &d) != 0) continue;
    unsigned bus = usb_api.get_bus_number(list[i]);
    unsigned addr = usb_api.get_device_address(list[i]);
    char mfg[128] = "", prod[128] = "", ser[128] = "";
    void *h = NULL;
    if (usb_api.open(list[i], &h) == 0 && h) {
      if (d.iManufacturer) {
        int n = usb_api.get_string_descriptor_ascii(h, d.iManufacturer, (unsigned char *)mfg, sizeof mfg - 1);
        if (n > 0) mfg[n] = '\0';
      }
      if (d.iProduct) {
        int n = usb_api.get_string_descriptor_ascii(h, d.iProduct, (unsigned char *)prod, sizeof prod - 1);
        if (n > 0) prod[n] = '\0';
      }
      if (d.iSerialNumber) {
        int n = usb_api.get_string_descriptor_ascii(h, d.iSerialNumber, (unsigned char *)ser, sizeof ser - 1);
        if (n > 0) ser[n] = '\0';
      }
      usb_api.close(h);
    }
    char row[768];
    snprintf(row, sizeof row, "%u:%u\t%u\t%u\t%u\t%u\t%u\t%u\t%u\t%s\t%s\t%s",
        bus, addr, (unsigned)d.idVendor, (unsigned)d.idProduct,
        (unsigned)d.bDeviceClass, (unsigned)d.bDeviceSubClass, (unsigned)d.bDeviceProtocol,
        (unsigned)d.bcdUSB, (unsigned)d.bcdDevice, mfg, prod, ser);
    push_str(out, row);
  }
  usb_api.free_device_list(list, 1);
  return out;
}

TsArray *ts_hw_usb_configs(TsString *bus_addr_str) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  if (!load_libusb()) return out;
  unsigned want_bus = 0, want_addr = 0;
  if (sscanf(tsi_cstr(bus_addr_str), "%u:%u", &want_bus, &want_addr) != 2) return out;
  void **list = NULL;
  ssize_t cnt = usb_api.get_device_list(usb_api.ctx, &list);
  if (cnt < 0 || !list) return out;
  for (ssize_t i = 0; i < cnt; i++) {
    if (usb_api.get_bus_number(list[i]) != want_bus || usb_api.get_device_address(list[i]) != want_addr) continue;
    UsbDeviceDesc d;
    if (usb_api.get_device_descriptor(list[i], &d) != 0) break;
    for (uint8_t c = 0; c < d.bNumConfigurations; c++) {
      UsbConfigDesc *cfg = NULL;
      if (usb_api.get_config_descriptor(list[i], c, &cfg) != 0 || !cfg) continue;
      char row[256];
      snprintf(row, sizeof row, "cfg\t%u", (unsigned)cfg->bConfigurationValue);
      push_str(out, row);
      for (uint8_t k = 0; k < cfg->bNumInterfaces; k++) {
        const UsbInterface *ifc = &cfg->interface[k];
        for (int a = 0; a < ifc->num_altsetting; a++) {
          const UsbInterfaceDesc *alt = &ifc->altsetting[a];
          snprintf(row, sizeof row, "alt\t%u\t%u\t%u\t%u\t%u",
              (unsigned)alt->bInterfaceNumber, (unsigned)alt->bAlternateSetting,
              (unsigned)alt->bInterfaceClass, (unsigned)alt->bInterfaceSubClass,
              (unsigned)alt->bInterfaceProtocol);
          push_str(out, row);
          for (uint8_t e = 0; e < alt->bNumEndpoints; e++) {
            const UsbEndpointDesc *ep = &alt->endpoint[e];
            unsigned num = ep->bEndpointAddress & 0x0fu;
            const char *dir = (ep->bEndpointAddress & 0x80u) ? "in" : "out";
            unsigned xfer = ep->bmAttributes & 0x03u;
            const char *type = xfer == 1 ? "isochronous" : (xfer == 2 ? "bulk" : (xfer == 3 ? "interrupt" : "control"));
            snprintf(row, sizeof row, "ep\t%u\t%s\t%s\t%u",
                num, dir, type, (unsigned)(ep->wMaxPacketSize & 0x07ffu));
            push_str(out, row);
          }
        }
      }
      usb_api.free_config_descriptor(cfg);
    }
    break;
  }
  usb_api.free_device_list(list, 1);
  return out;
}

typedef struct {
  void *dev;
  bool closed;
} UsbHandle;

static void usb_release(void *state) {
  UsbHandle *h = state;
  if (!h) return;
  if (!h->closed && h->dev && usb_api.ok) {
    usb_api.close(h->dev);
    h->dev = NULL;
    h->closed = true;
  }
  free(h);
}

TsMediaValue *ts_hw_usb_open(TsString *bus_addr_str) {
  if (!load_libusb()) return tsi_null;
  unsigned want_bus = 0, want_addr = 0;
  if (sscanf(tsi_cstr(bus_addr_str), "%u:%u", &want_bus, &want_addr) != 2) return tsi_null;
  void **list = NULL;
  ssize_t cnt = usb_api.get_device_list(usb_api.ctx, &list);
  if (cnt < 0 || !list) return tsi_null;
  void *opened = NULL;
  for (ssize_t i = 0; i < cnt; i++) {
    if (usb_api.get_bus_number(list[i]) == want_bus
        && usb_api.get_device_address(list[i]) == want_addr) {
      if (usb_api.open(list[i], &opened) != 0) opened = NULL;
      break;
    }
  }
  usb_api.free_device_list(list, 1);
  if (!opened) return tsi_null;
  if (usb_api.set_auto_detach_kernel_driver) {
    (void)usb_api.set_auto_detach_kernel_driver(opened, 1);
  }
  UsbHandle *h = calloc(1, sizeof *h);
  if (!h) {
    usb_api.close(opened);
    return tsi_null;
  }
  h->dev = opened;
  return tsi_media_value(h, usb_release);
}

double ts_hw_usb_ctl(TsMediaValue *handle, double op_d, double a_d, double b_d) {
  if (!handle || (void *)handle == tsi_null || !usb_api.ok) return -1;
  UsbHandle *h = handle->state;
  if (!h || h->closed || !h->dev) return -1;
  int op = (int)op_d, a = (int)a_d, b = (int)b_d;
  switch (op) {
    case 0: return (double)usb_api.set_configuration(h->dev, a);
    case 1: return (double)usb_api.claim_interface(h->dev, a);
    case 2: return (double)usb_api.release_interface(h->dev, a);
    case 3: return (double)usb_api.set_interface_alt_setting(h->dev, a, b);
    case 4: return (double)usb_api.clear_halt(h->dev, (unsigned char)a);
    case 5: return (double)usb_api.reset_device(h->dev);
    default: return -1;
  }
}

double ts_hw_usb_control(TsMediaValue *handle, double req_type, double req,
    double val, double idx, TsArray *data) {
  if (!handle || (void *)handle == tsi_null || !data || !usb_api.ok) return -1;
  tsi_view_validate(data);
  UsbHandle *h = handle->state;
  if (!h || h->closed || !h->dev) return -1;
  return (double)usb_api.control_transfer(h->dev, (uint8_t)req_type, (uint8_t)req,
      (uint16_t)val, (uint16_t)idx, (unsigned char *)data->data, (uint16_t)data->len, 5000);
}

double ts_hw_usb_transfer(TsMediaValue *handle, double endpoint, TsArray *data, int32_t is_interrupt) {
  if (!handle || (void *)handle == tsi_null || !data || !usb_api.ok) return -1;
  tsi_view_validate(data);
  UsbHandle *h = handle->state;
  if (!h || h->closed || !h->dev) return -1;
  int transferred = 0;
  int rc = is_interrupt
      ? usb_api.interrupt_transfer(h->dev, (unsigned char)endpoint, (unsigned char *)data->data,
            (int)data->len, &transferred, 5000)
      : usb_api.bulk_transfer(h->dev, (unsigned char)endpoint, (unsigned char *)data->data,
            (int)data->len, &transferred, 5000);
  if (rc < 0) return (double)rc;
  return (double)transferred;
}

void ts_hw_usb_close(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null || !usb_api.ok) return;
  UsbHandle *h = handle->state;
  if (!h || h->closed) return;
  h->closed = true;
  if (h->dev) usb_api.close(h->dev);
  h->dev = NULL;
}

// ---- Web Bluetooth (BlueZ D-Bus via dlopen("libdbus-1.so.3")) --------------

typedef struct {
  const char *name;
  const char *message;
  unsigned int dummy1 : 1;
  unsigned int dummy2 : 1;
  unsigned int dummy3 : 1;
  unsigned int dummy4 : 1;
  unsigned int dummy5 : 1;
  void *padding1;
} TsDBusError;

typedef struct {
  void *dummy1;
  void *dummy2;
  uint32_t dummy3;
  int dummy4;
  int dummy5;
  int dummy6;
  int dummy7;
  int dummy8;
  int dummy9;
  int dummy10;
  int dummy11;
  int pad1;
  void *pad2;
  void *pad3;
} TsDBusIter;

typedef struct {
  void *lib;
  void (*error_init)(TsDBusError *err);
  void (*error_free)(TsDBusError *err);
  void *(*bus_get)(int type, TsDBusError *err);
  void (*bus_add_match)(void *conn, const char *rule, TsDBusError *err);
  void (*bus_remove_match)(void *conn, const char *rule, TsDBusError *err);
  void *(*msg_new_method_call)(const char *dest, const char *path, const char *iface, const char *method);
  void (*msg_unref)(void *msg);
  int (*msg_is_signal)(void *msg, const char *iface, const char *name);
  const char *(*msg_get_path)(void *msg);
  void *(*conn_send_with_reply_and_block)(void *conn, void *msg, int timeout_ms, TsDBusError *err);
  int (*conn_read_write)(void *conn, int timeout_ms);
  void *(*conn_pop_message)(void *conn);
  int (*iter_init)(void *msg, TsDBusIter *iter);
  int (*iter_get_arg_type)(TsDBusIter *iter);
  void (*iter_recurse)(TsDBusIter *iter, TsDBusIter *sub);
  int (*iter_next)(TsDBusIter *iter);
  void (*iter_get_basic)(TsDBusIter *iter, void *val);
  void (*iter_init_append)(void *msg, TsDBusIter *iter);
  int (*iter_append_basic)(TsDBusIter *iter, int type, const void *val);
  int (*iter_open_container)(TsDBusIter *iter, int type, const char *sig, TsDBusIter *sub);
  int (*iter_close_container)(TsDBusIter *iter, TsDBusIter *sub);
  int (*iter_append_fixed_array)(TsDBusIter *iter, int elem_type, const void *val, int n_elems);
  void (*iter_get_fixed_array)(TsDBusIter *iter, void *val, int *n_elems);
  bool tried;
  bool ok;
} DBusApi;

static DBusApi dbus_api;

static bool load_dbus(void) {
  if (dbus_api.tried) return dbus_api.ok;
  dbus_api.tried = true;
  dbus_api.lib = dlopen("libdbus-1.so.3", RTLD_LAZY | RTLD_LOCAL);
  if (!dbus_api.lib) return false;
#define LOAD(f, sym) do { *(void **)(&dbus_api.f) = dlsym(dbus_api.lib, sym); if (!dbus_api.f) return false; } while (0)
  LOAD(error_init, "dbus_error_init");
  LOAD(error_free, "dbus_error_free");
  LOAD(bus_get, "dbus_bus_get");
  LOAD(bus_add_match, "dbus_bus_add_match");
  LOAD(bus_remove_match, "dbus_bus_remove_match");
  LOAD(msg_new_method_call, "dbus_message_new_method_call");
  LOAD(msg_unref, "dbus_message_unref");
  LOAD(msg_is_signal, "dbus_message_is_signal");
  LOAD(msg_get_path, "dbus_message_get_path");
  LOAD(conn_send_with_reply_and_block, "dbus_connection_send_with_reply_and_block");
  LOAD(conn_read_write, "dbus_connection_read_write");
  LOAD(conn_pop_message, "dbus_connection_pop_message");
  LOAD(iter_init, "dbus_message_iter_init");
  LOAD(iter_get_arg_type, "dbus_message_iter_get_arg_type");
  LOAD(iter_recurse, "dbus_message_iter_recurse");
  LOAD(iter_next, "dbus_message_iter_next");
  LOAD(iter_get_basic, "dbus_message_iter_get_basic");
  LOAD(iter_init_append, "dbus_message_iter_init_append");
  LOAD(iter_append_basic, "dbus_message_iter_append_basic");
  LOAD(iter_open_container, "dbus_message_iter_open_container");
  LOAD(iter_close_container, "dbus_message_iter_close_container");
  LOAD(iter_append_fixed_array, "dbus_message_iter_append_fixed_array");
  LOAD(iter_get_fixed_array, "dbus_message_iter_get_fixed_array");
#undef LOAD
  dbus_api.ok = true;
  return true;
}

static void *bluez_get_objects(void) {
  if (!load_dbus()) return NULL;
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return NULL;
  }
  void *msg = dbus_api.msg_new_method_call("org.bluez", "/",
      "org.freedesktop.DBus.ObjectManager", "GetManagedObjects");
  if (!msg) return NULL;
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 2000, &err);
  dbus_api.msg_unref(msg);
  if (err.name) {
    dbus_api.error_free(&err);
    if (reply) dbus_api.msg_unref(reply);
    return NULL;
  }
  return reply;
}

static bool bluez_find_adapter(char *out_path, size_t cap) {
  void *reply = bluez_get_objects();
  if (!reply) return false;
  bool found = false;
  TsDBusIter root, objs;
  if (dbus_api.iter_init(reply, &root) && dbus_api.iter_get_arg_type(&root) == 'a') {
    dbus_api.iter_recurse(&root, &objs);
    while (!found && dbus_api.iter_get_arg_type(&objs) == 'e') {
      TsDBusIter entry, ifaces;
      dbus_api.iter_recurse(&objs, &entry);
      const char *obj_path = NULL;
      if (dbus_api.iter_get_arg_type(&entry) == 'o') dbus_api.iter_get_basic(&entry, &obj_path);
      if (obj_path && dbus_api.iter_next(&entry) && dbus_api.iter_get_arg_type(&entry) == 'a') {
        dbus_api.iter_recurse(&entry, &ifaces);
        while (!found && dbus_api.iter_get_arg_type(&ifaces) == 'e') {
          TsDBusIter ie;
          dbus_api.iter_recurse(&ifaces, &ie);
          const char *iface = NULL;
          if (dbus_api.iter_get_arg_type(&ie) == 's') {
            dbus_api.iter_get_basic(&ie, &iface);
            if (iface && strcmp(iface, "org.bluez.Adapter1") == 0) {
              snprintf(out_path, cap, "%s", obj_path);
              found = true;
            }
          }
          dbus_api.iter_next(&ifaces);
        }
      }
      dbus_api.iter_next(&objs);
    }
  }
  dbus_api.msg_unref(reply);
  return found;
}

int32_t ts_hw_bt_available(void) {
  char path[128];
  return bluez_find_adapter(path, sizeof path) ? 1 : 0;
}

int32_t ts_hw_bt_discover(int32_t start) {
  char adapter[128];
  if (!bluez_find_adapter(adapter, sizeof adapter)) return 0;
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return 0;
  }
  void *msg = dbus_api.msg_new_method_call("org.bluez", adapter,
      "org.bluez.Adapter1", start ? "StartDiscovery" : "StopDiscovery");
  if (!msg) return 0;
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 3000, &err);
  dbus_api.msg_unref(msg);
  int ok = (reply != NULL && err.name == NULL) ? 1 : 0;
  if (err.name) dbus_api.error_free(&err);
  if (reply) dbus_api.msg_unref(reply);
  return ok;
}

static void collect_str_array(TsDBusIter *var_iter, char *out, size_t cap) {
  out[0] = '\0';
  if (dbus_api.iter_get_arg_type(var_iter) != 'a') return;
  TsDBusIter arr;
  dbus_api.iter_recurse(var_iter, &arr);
  size_t pos = 0;
  while (dbus_api.iter_get_arg_type(&arr) == 's') {
    const char *s = NULL;
    dbus_api.iter_get_basic(&arr, &s);
    if (s && pos + strlen(s) + 2 < cap) {
      if (pos > 0) out[pos++] = ',';
      size_t n = strlen(s);
      memcpy(out + pos, s, n);
      pos += n;
      out[pos] = '\0';
    }
    dbus_api.iter_next(&arr);
  }
}

TsArray *ts_hw_bt_devices(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  void *reply = bluez_get_objects();
  if (!reply) return out;
  TsDBusIter root, objs;
  if (dbus_api.iter_init(reply, &root) && dbus_api.iter_get_arg_type(&root) == 'a') {
    dbus_api.iter_recurse(&root, &objs);
    while (dbus_api.iter_get_arg_type(&objs) == 'e') {
      TsDBusIter entry, ifaces;
      dbus_api.iter_recurse(&objs, &entry);
      const char *obj_path = NULL;
      if (dbus_api.iter_get_arg_type(&entry) == 'o') dbus_api.iter_get_basic(&entry, &obj_path);
      if (obj_path && dbus_api.iter_next(&entry) && dbus_api.iter_get_arg_type(&entry) == 'a') {
        dbus_api.iter_recurse(&entry, &ifaces);
        while (dbus_api.iter_get_arg_type(&ifaces) == 'e') {
          TsDBusIter ie;
          dbus_api.iter_recurse(&ifaces, &ie);
          const char *iface = NULL;
          if (dbus_api.iter_get_arg_type(&ie) == 's') dbus_api.iter_get_basic(&ie, &iface);
          if (iface && strcmp(iface, "org.bluez.Device1") == 0
              && dbus_api.iter_next(&ie) && dbus_api.iter_get_arg_type(&ie) == 'a') {
            char addr[64] = "", name[128] = "", uuids[1024] = "";
            TsDBusIter props;
            dbus_api.iter_recurse(&ie, &props);
            while (dbus_api.iter_get_arg_type(&props) == 'e') {
              TsDBusIter pe, var;
              dbus_api.iter_recurse(&props, &pe);
              const char *key = NULL;
              if (dbus_api.iter_get_arg_type(&pe) == 's') dbus_api.iter_get_basic(&pe, &key);
              if (key && dbus_api.iter_next(&pe) && dbus_api.iter_get_arg_type(&pe) == 'v') {
                dbus_api.iter_recurse(&pe, &var);
                if (strcmp(key, "Address") == 0 && dbus_api.iter_get_arg_type(&var) == 's') {
                  const char *v = NULL;
                  dbus_api.iter_get_basic(&var, &v);
                  if (v) snprintf(addr, sizeof addr, "%s", v);
                } else if ((strcmp(key, "Name") == 0 || (strcmp(key, "Alias") == 0 && name[0] == '\0'))
                    && dbus_api.iter_get_arg_type(&var) == 's') {
                  const char *v = NULL;
                  dbus_api.iter_get_basic(&var, &v);
                  if (v) snprintf(name, sizeof name, "%s", v);
                } else if (strcmp(key, "UUIDs") == 0) {
                  collect_str_array(&var, uuids, sizeof uuids);
                }
              }
              dbus_api.iter_next(&props);
            }
            char row[1536];
            snprintf(row, sizeof row, "%s\t%s\t%s\t%s", obj_path, addr, name, uuids);
            push_str(out, row);
          }
          dbus_api.iter_next(&ifaces);
        }
      }
      dbus_api.iter_next(&objs);
    }
  }
  dbus_api.msg_unref(reply);
  return out;
}

int32_t ts_hw_bt_connect(TsString *path_str, int32_t connect) {
  if (!load_dbus()) return 0;
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return 0;
  }
  void *msg = dbus_api.msg_new_method_call("org.bluez", tsi_cstr(path_str),
      "org.bluez.Device1", connect ? "Connect" : "Disconnect");
  if (!msg) return 0;
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 10000, &err);
  dbus_api.msg_unref(msg);
  int ok = (reply != NULL && err.name == NULL) ? 1 : 0;
  if (err.name) dbus_api.error_free(&err);
  if (reply) dbus_api.msg_unref(reply);
  return ok;
}

TsArray *ts_hw_bt_gatt_list(TsString *dev_path_str) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  const char *prefix = tsi_cstr(dev_path_str);
  size_t plen = strlen(prefix);
  void *reply = bluez_get_objects();
  if (!reply) return out;
  TsDBusIter root, objs;
  if (dbus_api.iter_init(reply, &root) && dbus_api.iter_get_arg_type(&root) == 'a') {
    dbus_api.iter_recurse(&root, &objs);
    while (dbus_api.iter_get_arg_type(&objs) == 'e') {
      TsDBusIter entry, ifaces;
      dbus_api.iter_recurse(&objs, &entry);
      const char *obj_path = NULL;
      if (dbus_api.iter_get_arg_type(&entry) == 'o') dbus_api.iter_get_basic(&entry, &obj_path);
      if (obj_path && strncmp(obj_path, prefix, plen) == 0 && obj_path[plen] == '/'
          && dbus_api.iter_next(&entry) && dbus_api.iter_get_arg_type(&entry) == 'a') {
        dbus_api.iter_recurse(&entry, &ifaces);
        while (dbus_api.iter_get_arg_type(&ifaces) == 'e') {
          TsDBusIter ie;
          dbus_api.iter_recurse(&ifaces, &ie);
          const char *iface = NULL;
          if (dbus_api.iter_get_arg_type(&ie) == 's') dbus_api.iter_get_basic(&ie, &iface);
          const char *kind = NULL;
          if (iface && strcmp(iface, "org.bluez.GattService1") == 0) kind = "service";
          else if (iface && strcmp(iface, "org.bluez.GattCharacteristic1") == 0) kind = "char";
          else if (iface && strcmp(iface, "org.bluez.GattDescriptor1") == 0) kind = "desc";
          if (kind && dbus_api.iter_next(&ie) && dbus_api.iter_get_arg_type(&ie) == 'a') {
            char uuid[64] = "", parent[256] = "", fl[256] = "";
            TsDBusIter props;
            dbus_api.iter_recurse(&ie, &props);
            while (dbus_api.iter_get_arg_type(&props) == 'e') {
              TsDBusIter pe, var;
              dbus_api.iter_recurse(&props, &pe);
              const char *key = NULL;
              if (dbus_api.iter_get_arg_type(&pe) == 's') dbus_api.iter_get_basic(&pe, &key);
              if (key && dbus_api.iter_next(&pe) && dbus_api.iter_get_arg_type(&pe) == 'v') {
                dbus_api.iter_recurse(&pe, &var);
                if (strcmp(key, "UUID") == 0 && dbus_api.iter_get_arg_type(&var) == 's') {
                  const char *v = NULL;
                  dbus_api.iter_get_basic(&var, &v);
                  if (v) snprintf(uuid, sizeof uuid, "%s", v);
                } else if ((strcmp(key, "Service") == 0 || strcmp(key, "Characteristic") == 0)
                    && dbus_api.iter_get_arg_type(&var) == 'o') {
                  const char *v = NULL;
                  dbus_api.iter_get_basic(&var, &v);
                  if (v) snprintf(parent, sizeof parent, "%s", v);
                } else if (strcmp(key, "Flags") == 0) {
                  collect_str_array(&var, fl, sizeof fl);
                }
              }
              dbus_api.iter_next(&props);
            }
            char row[1024];
            snprintf(row, sizeof row, "%s\t%s\t%s\t%s\t%s", kind, obj_path, uuid, parent, fl);
            push_str(out, row);
          }
          dbus_api.iter_next(&ifaces);
        }
      }
      dbus_api.iter_next(&objs);
    }
  }
  dbus_api.msg_unref(reply);
  return out;
}

double ts_hw_bt_gatt_read(TsString *path_str, int32_t is_descriptor, TsArray *out) {
  if (!load_dbus() || !out) return -1;
  tsi_view_validate(out);
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return -1;
  }
  const char *iface = is_descriptor ? "org.bluez.GattDescriptor1" : "org.bluez.GattCharacteristic1";
  void *msg = dbus_api.msg_new_method_call("org.bluez", tsi_cstr(path_str), iface, "ReadValue");
  if (!msg) return -1;
  TsDBusIter args, dict;
  dbus_api.iter_init_append(msg, &args);
  dbus_api.iter_open_container(&args, 'a', "{sv}", &dict);
  dbus_api.iter_close_container(&args, &dict);
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 5000, &err);
  dbus_api.msg_unref(msg);
  if (!reply || err.name) {
    if (err.name) dbus_api.error_free(&err);
    if (reply) dbus_api.msg_unref(reply);
    return -1;
  }
  double got = -1;
  TsDBusIter root, arr;
  if (dbus_api.iter_init(reply, &root) && dbus_api.iter_get_arg_type(&root) == 'a') {
    dbus_api.iter_recurse(&root, &arr);
    const uint8_t *bytes = NULL;
    int n = 0;
    dbus_api.iter_get_fixed_array(&arr, &bytes, &n);
    if (n >= 0 && bytes) {
      int64_t copy = n < out->len ? n : out->len;
      if (copy > 0) memcpy(out->data, bytes, (size_t)copy);
      got = (double)copy;
    } else if (n == 0) {
      got = 0;
    }
  }
  dbus_api.msg_unref(reply);
  return got;
}

int32_t ts_hw_bt_gatt_write(TsString *path_str, int32_t is_descriptor, TsArray *data, int32_t with_response) {
  if (!load_dbus() || !data) return 0;
  tsi_view_validate(data);
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return 0;
  }
  const char *iface = is_descriptor ? "org.bluez.GattDescriptor1" : "org.bluez.GattCharacteristic1";
  void *msg = dbus_api.msg_new_method_call("org.bluez", tsi_cstr(path_str), iface, "WriteValue");
  if (!msg) return 0;
  TsDBusIter args, arr, dict;
  dbus_api.iter_init_append(msg, &args);
  dbus_api.iter_open_container(&args, 'a', "y", &arr);
  const uint8_t *ptr = (const uint8_t *)data->data;
  dbus_api.iter_append_fixed_array(&arr, 'y', &ptr, (int)data->len);
  dbus_api.iter_close_container(&args, &arr);
  dbus_api.iter_open_container(&args, 'a', "{sv}", &dict);
  if (!is_descriptor) {
    TsDBusIter entry, var;
    const char *key = "type";
    const char *val = with_response ? "request" : "command";
    dbus_api.iter_open_container(&dict, 'e', NULL, &entry);
    dbus_api.iter_append_basic(&entry, 's', &key);
    dbus_api.iter_open_container(&entry, 'v', "s", &var);
    dbus_api.iter_append_basic(&var, 's', &val);
    dbus_api.iter_close_container(&entry, &var);
    dbus_api.iter_close_container(&dict, &entry);
  }
  dbus_api.iter_close_container(&args, &dict);
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 5000, &err);
  dbus_api.msg_unref(msg);
  int ok = (reply != NULL && err.name == NULL) ? 1 : 0;
  if (err.name) dbus_api.error_free(&err);
  if (reply) dbus_api.msg_unref(reply);
  return ok;
}

int32_t ts_hw_bt_gatt_notify(TsString *char_path_str, int32_t enable) {
  if (!load_dbus()) return 0;
  const char *path = tsi_cstr(char_path_str);
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return 0;
  }
  char rule[512];
  snprintf(rule, sizeof rule,
      "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='%s'",
      path);
  if (enable) {
    dbus_api.bus_add_match(conn, rule, &err);
    if (err.name) dbus_api.error_free(&err);
  } else {
    dbus_api.bus_remove_match(conn, rule, &err);
    if (err.name) dbus_api.error_free(&err);
  }
  void *msg = dbus_api.msg_new_method_call("org.bluez", path,
      "org.bluez.GattCharacteristic1", enable ? "StartNotify" : "StopNotify");
  if (!msg) return 0;
  void *reply = dbus_api.conn_send_with_reply_and_block(conn, msg, 5000, &err);
  dbus_api.msg_unref(msg);
  int ok = (reply != NULL && err.name == NULL) ? 1 : 0;
  if (err.name) dbus_api.error_free(&err);
  if (reply) dbus_api.msg_unref(reply);
  return ok;
}

double ts_hw_bt_gatt_poll(TsString *char_path_str, TsArray *out) {
  if (!load_dbus() || !out) return -1;
  tsi_view_validate(out);
  const char *want_path = tsi_cstr(char_path_str);
  TsDBusError err;
  dbus_api.error_init(&err);
  void *conn = dbus_api.bus_get(1, &err);
  if (!conn || err.name) {
    dbus_api.error_free(&err);
    return -1;
  }
  dbus_api.conn_read_write(conn, 0);
  for (;;) {
    void *msg = dbus_api.conn_pop_message(conn);
    if (!msg) break;
    if (dbus_api.msg_is_signal(msg, "org.freedesktop.DBus.Properties", "PropertiesChanged")) {
      const char *mpath = dbus_api.msg_get_path(msg);
      if (mpath && strcmp(mpath, want_path) == 0) {
        TsDBusIter root, props;
        if (dbus_api.iter_init(msg, &root) && dbus_api.iter_next(&root)
            && dbus_api.iter_get_arg_type(&root) == 'a') {
          dbus_api.iter_recurse(&root, &props);
          while (dbus_api.iter_get_arg_type(&props) == 'e') {
            TsDBusIter pe, var, arr;
            dbus_api.iter_recurse(&props, &pe);
            const char *key = NULL;
            if (dbus_api.iter_get_arg_type(&pe) == 's') dbus_api.iter_get_basic(&pe, &key);
            if (key && strcmp(key, "Value") == 0 && dbus_api.iter_next(&pe)
                && dbus_api.iter_get_arg_type(&pe) == 'v') {
              dbus_api.iter_recurse(&pe, &var);
              if (dbus_api.iter_get_arg_type(&var) == 'a') {
                dbus_api.iter_recurse(&var, &arr);
                const uint8_t *bytes = NULL;
                int n = 0;
                dbus_api.iter_get_fixed_array(&arr, &bytes, &n);
                int64_t copy = n < out->len ? n : out->len;
                if (copy > 0 && bytes) memcpy(out->data, bytes, (size_t)copy);
                dbus_api.msg_unref(msg);
                return (double)(copy >= 0 ? copy : 0);
              }
            }
            dbus_api.iter_next(&props);
          }
        }
      }
    }
    dbus_api.msg_unref(msg);
  }
  return -1;
}
