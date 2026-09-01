// The whole of what BoringSSL wants from the C++ standard library, which is
// three symbols.
//
// `runtime/personality.c` took libstdc++ off the link line, and vendoring a
// TLS stack written in C++ is the obvious way to put it back. It does not have
// to. Built `-fno-exceptions -fno-rtti`, BoringSSL reaches for nothing in the
// standard library by name; what is left is two symbols the compiler emits
// calls to on its own:
//
//   - the sized `operator delete`, which every C++ destructor path calls;
//   - `std::__throw_out_of_range_fmt`, which is what libstdc++'s headers
//     compile a bounds-checked container access into;
//   - `std::__throw_bad_optional_access`, which is the same thing one header
//     along: the SSL layer reads a `std::optional` the handshake filled, and
//     an unoptimised build keeps the check the optimiser would have folded.
//     It appeared when `node:tls` made that layer reachable, and only under
//     `--sanitize`, which is the build with no optimiser to fold it.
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
  fputs("tsllvm: an empty optional inside the TLS library\n", stderr);
  abort();
}
}  // namespace std
