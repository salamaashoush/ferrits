// The whole of what BoringSSL wants from the C++ standard library, which is
// two symbols.
//
// `runtime/personality.c` took libstdc++ off the link line, and vendoring a
// TLS stack written in C++ is the obvious way to put it back. It does not have
// to. Built `-fno-exceptions -fno-rtti`, BoringSSL reaches for nothing in the
// standard library by name; what is left is two symbols the compiler emits
// calls to on its own:
//
//   - the sized `operator delete`, which every C++ destructor path calls;
//   - `std::__throw_out_of_range_fmt`, which is what libstdc++'s headers
//     compile a bounds-checked container access into.
//
// Defining them here resolves both without `-lstdc++`, so a program that
// hashes or opens a TLS connection still links no C++ standard library at all.
// Measured: a working TLS client is 1,486,424 bytes with libstdc++ statically
// linked and 1,408,104 with these two, and carries no `__cxa_*` symbol.
//
// This is the same argument `__cxa_demangle` in `core.c` makes, one library
// further along.
#include <cstddef>
#include <cstdio>
#include <cstdlib>

void operator delete(void *p, size_t) noexcept { free(p); }

// Weak, because `ada` is C++ that does use the standard library, so a program
// which touches a URL links libstdc++ and brings the real one. Strong here
// meant a duplicate symbol and no URL program linked at all.
namespace std {
__attribute__((weak, noreturn)) void __throw_out_of_range_fmt(const char *fmt, ...);
// Not reachable: BoringSSL bounds-checks its own indexing, and this is the
// out-of-line half of an assertion that never fires. Aborting rather than
// returning keeps a mistake here a crash at the mistake.
__attribute__((weak, noreturn)) void __throw_out_of_range_fmt(const char *fmt, ...) {
  (void)fmt;
  fputs("tsllvm: out of range inside the crypto library\n", stderr);
  abort();
}
}  // namespace std
