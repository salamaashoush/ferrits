/*
 * dav1d's configuration for this runtime, written in place of the one its
 * meson build generates. Every architecture is off and there is no assembly:
 * the C functions are the ones every build of dav1d is checked against, and
 * a decoded frame is the same bytes either way.
 */
#ifndef DAV1D_TSLLVM_CONFIG_H
#define DAV1D_TSLLVM_CONFIG_H

#define ARCH_AARCH64 0
#define ARCH_ARM 0
#define ARCH_LOONGARCH 0
#define ARCH_LOONGARCH32 0
#define ARCH_LOONGARCH64 0
#define ARCH_PPC64LE 0
#define ARCH_RISCV 0
#define ARCH_RV32 0
#define ARCH_RV64 0
#define ARCH_X86 0
#define ARCH_X86_32 0
#define ARCH_X86_64 0

#define CONFIG_16BPC 1
#define CONFIG_8BPC 1
#define CONFIG_LOG 0

#define ENDIANNESS_BIG 0

#define HAVE_ASM 0
#define TRIM_DSP_FUNCTIONS 0

#define HAVE_C11_GENERIC 1
#define HAVE_CLOCK_GETTIME 1
#define HAVE_POSIX_MEMALIGN 1
#define HAVE_UNISTD_H 1
#define HAVE_SYS_TYPES_H 1
#define HAVE_IO_H 0
#define HAVE_GETAUXVAL 0
#define HAVE_ELF_AUX_INFO 0

#if defined(__linux__)
#define HAVE_ALIGNED_ALLOC 1
#define HAVE_MEMALIGN 1
#define HAVE_DLSYM 1
#define HAVE_PTHREAD_SETNAME_NP 1
#define HAVE_PTHREAD_GETAFFINITY_NP 1
#define HAVE_PTHREAD_SETAFFINITY_NP 1
#elif defined(__APPLE__)
#define HAVE_ALIGNED_ALLOC 1
#define HAVE_MEMALIGN 0
#define HAVE_DLSYM 1
#define HAVE_PTHREAD_SETNAME_NP 1
#else
#define HAVE_ALIGNED_ALLOC 0
#define HAVE_MEMALIGN 0
#define HAVE_DLSYM 0
#define HAVE_PTHREAD_SETNAME_NP 0
#endif

#endif
