// The whole of what the runtime's C++ wants from the C++ standard library.
//
// `runtime/personality.c` took libstdc++ off the link line, and vendoring
// libraries written in C++ is the obvious way to put it back. It does not have
// to. Built `-fno-exceptions -fno-rtti`, BoringSSL and ada reach for nothing in
// the standard library by name; what is left is what the compiler and the
// headers emit calls to on their own:
//
//   - `operator new` and `delete`, which every `std::string` and container
//     calls, and `std::nothrow` beside them;
//   - the `std::__throw_*` helpers libstdc++'s headers compile a failed
//     check into, which in the library throw and here stop the program, the
//     callers having been built unable to unwind anyway;
//   - the guard pair a function-local static is initialised under;
//   - `std::ios_base_library_init`, which `<iostream>` names in every unit
//     that includes it whether or not it prints. ada includes it for a
//     logging macro that is compiled out, and the one reference was what
//     pulled iostream, every locale facet and the exception machinery into
//     every program: a hello world was 600 KB, 445 KB of it libstdc++.
//
// Each is weak where libstdc++ has its own, so a unit that does use the
// library, and pulls the member that defines the real one, gets that one.
// Weak definitions in an archive member resolve references from objects
// already in the link but do not bring the member in by themselves, so the
// shim's member is brought in by the replaceable operators, which are strong.
//
// This is the same argument `__cxa_demangle` in `core.c` makes, one library
// further along.
#include <cstddef>
#include <cstdio>
#include <cstdlib>

#include <new>
#include <pthread.h>

[[noreturn]] static void out_of_memory() {
  fputs("ferrits: out of memory\n", stderr);
  abort();
}

void *operator new(size_t n) {
  void *p = malloc(n ? n : 1);
  if (!p) out_of_memory();
  return p;
}
void *operator new[](size_t n) { return operator new(n); }
void *operator new(size_t n, const std::nothrow_t &) noexcept { return malloc(n ? n : 1); }
void *operator new[](size_t n, const std::nothrow_t &) noexcept { return malloc(n ? n : 1); }
void operator delete(void *p) noexcept { free(p); }
void operator delete[](void *p) noexcept { free(p); }
void operator delete(void *p, size_t) noexcept { free(p); }
void operator delete[](void *p, size_t) noexcept { free(p); }
void operator delete(void *p, const std::nothrow_t &) noexcept { free(p); }
void operator delete[](void *p, const std::nothrow_t &) noexcept { free(p); }

// One lock for every guarded static, held across the initialiser. Recursive,
// because an initialiser may reach another function's static; contention is
// the first use of each, once a program. Made by attribute rather than by
// glibc's static initialiser, which neither macOS nor wasi-libc has.
static pthread_mutex_t guard_lock;
static pthread_once_t guard_made = PTHREAD_ONCE_INIT;
static void make_guard_lock() {
  pthread_mutexattr_t recursive;
  pthread_mutexattr_init(&recursive);
  pthread_mutexattr_settype(&recursive, PTHREAD_MUTEX_RECURSIVE);
  pthread_mutex_init(&guard_lock, &recursive);
  pthread_mutexattr_destroy(&recursive);
}

extern "C" {
// A pure virtual reached through a vtable, which a correct program never does.
__attribute__((weak, noreturn)) void __cxa_pure_virtual() {
  fputs("ferrits: a pure virtual called inside a C++ library\n", stderr);
  abort();
}
__attribute__((weak)) int __cxa_guard_acquire(long long *g) {
  if (__atomic_load_n(reinterpret_cast<char *>(g), __ATOMIC_ACQUIRE)) return 0;
  pthread_once(&guard_made, make_guard_lock);
  pthread_mutex_lock(&guard_lock);
  if (*reinterpret_cast<char *>(g)) {
    pthread_mutex_unlock(&guard_lock);
    return 0;
  }
  return 1;
}
__attribute__((weak)) void __cxa_guard_release(long long *g) {
  __atomic_store_n(reinterpret_cast<char *>(g), 1, __ATOMIC_RELEASE);
  pthread_mutex_unlock(&guard_lock);
}
__attribute__((weak)) void __cxa_guard_abort(long long *) { pthread_mutex_unlock(&guard_lock); }
}

namespace std {
__attribute__((weak)) extern const nothrow_t nothrow{};

__attribute__((weak)) void ios_base_library_init() {}

[[noreturn]] static void failed(const char *what) {
  fprintf(stderr, "ferrits: %s inside a C++ library\n", what ? what : "a failed check");
  abort();
}
__attribute__((weak, noreturn)) void __throw_length_error(const char *what) { failed(what); }
__attribute__((weak, noreturn)) void __throw_logic_error(const char *what) { failed(what); }
__attribute__((weak, noreturn)) void __throw_out_of_range(const char *what) { failed(what); }
__attribute__((weak, noreturn)) void __throw_invalid_argument(const char *what) { failed(what); }
__attribute__((weak, noreturn)) void __throw_bad_alloc() { out_of_memory(); }
// libc++, which wasi-sdk builds against, defines this one inline in `<new>`.
#ifdef __GLIBCXX__
__attribute__((weak, noreturn)) void __throw_bad_array_new_length() { out_of_memory(); }
#endif
__attribute__((weak, noreturn)) void __glibcxx_assert_fail(const char *file, int line, const char *function,
                                                           const char *condition) noexcept {
  fprintf(stderr, "ferrits: %s:%d: %s: assertion '%s' failed inside a C++ library\n", file, line, function,
          condition);
  abort();
}

__attribute__((weak, noreturn)) void __throw_out_of_range_fmt(const char *fmt, ...);
// Not reachable: BoringSSL and ada bounds-check their own indexing, and this
// is the out-of-line half of an assertion that never fires. Aborting rather
// than returning keeps a mistake here a crash at the mistake.
__attribute__((weak, noreturn)) void __throw_out_of_range_fmt(const char *fmt, ...) {
  failed(fmt);
}
// Strong, where the one above is weak, and the difference is the whole reason
// this comment exists.
//
// A weak definition in an archive member does not cause that member to be
// linked: the linker resolves against it if the member is already in, and
// leaves the reference undefined otherwise. `cxxshim.cc.o` is in this
// runtime's archive, so a weak definition here is only found by a program that
// pulled the object in for something else, which under `--sanitize` is no
// program at all.
//
// Strong is safe here because nothing else defines it: `libstdc++.a` on this
// platform has no `__throw_bad_optional_access` at all, which is why the
// reference was undefined rather than resolved. `__throw_out_of_range_fmt`
// above is the opposite case and stays weak.
[[noreturn]] void __throw_bad_optional_access();
// Not reachable: every `std::optional` the SSL layer reads is one the
// handshake filled on the path that reads it.
[[noreturn]] void __throw_bad_optional_access() {
  fputs("ferrits: an empty optional inside the TLS library\n", stderr);
  abort();
}
}  // namespace std
