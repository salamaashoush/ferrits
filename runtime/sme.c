// What compiler-rt's SME support routines read to ask whether the machine has
// SME, for the one caller that needs them: libyuv's SME rows, whose
// `__arm_new("za")` functions call `__arm_tpidr2_save` on the way in. Chrome's
// clang links those routines from compiler-rt; zig's runtime has none of them
// and libgcc has had them only since GCC 14, so
// `vendor/compiler-rt/lib/builtins/aarch64/sme-abi.S` is compiler-rt's own at
// the revision Chrome 154's clang is.
//
// The word they read is compiler-rt's function-multiversioning state, whose
// initialiser is the rest of compiler-rt's CPU model and would bring its
// outline-atomics flag with it, a symbol zig's runtime and libgcc both define.
// The build renames the word to this one instead, so a toolchain that has a
// word of its own keeps it, and this sets the three bits the routines read.

#if defined(__aarch64__) && defined(__linux__)

#include <sys/auxv.h>

// `FEAT_SVE`, `FEAT_SME` and `FEAT_SME2` as `AArch64CPUFeatures.inc` numbers
// them, from the kernel's `HWCAP_SVE`, `HWCAP2_SME` and `HWCAP2_SME2`. Only
// the assembly reads it, so this declaration is the only one C has.
extern unsigned long long tsi_aarch64_cpu_features;
unsigned long long tsi_aarch64_cpu_features;

__attribute__((constructor)) static void tsi_sme_features(void) {
  const unsigned long hwcap = getauxval(AT_HWCAP), hwcap2 = getauxval(AT_HWCAP2);
  unsigned long long features = 0;
  if (hwcap & (1UL << 22)) features |= 1ULL << 30;
  if (hwcap2 & (1UL << 23)) features |= 1ULL << 42;
  if (hwcap2 & (1UL << 37)) features |= 1ULL << 57;
  tsi_aarch64_cpu_features = features;
}

#endif
