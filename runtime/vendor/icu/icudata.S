// The ICU data package, carried rather than found.
//
// `udata.cpp` declares `U_ICUDATA_ENTRY_POINT` and falls back to it when
// nothing has called `udata_setCommonData`. That is ICU's static data
// packaging and the whole of it: the symbol is the `.dat` file's bytes on a
// sixteen-byte boundary, which is what `stubdata.cpp` provides an empty one of
// so the data tools can be built before there is any data.
//
// `genccode` is the tool ICU ships for this and it writes one `.byte` per
// octet, which over 31.6 MB is a hundred megabytes of assembly text for an
// object `.incbin` produces from the file itself.
//
// The name is the version's: `U_ICUDATA_ENTRY_POINT` expands through
// `U_DEF_ICUDATA_ENTRY_POINT(78, )` to `icudt78_dat`, so an ICU upgrade
// renames this and the file beside it.

#if defined(__APPLE__)
    .section __TEXT,__const
    .globl _icudt78_dat
    .p2align 4
_icudt78_dat:
    .incbin "icudt78l.dat"
#elif defined(__wasm__)
    .section .rodata.icudt78_dat,"",@
    .globl icudt78_dat
    .p2align 4
icudt78_dat:
    .incbin "icudt78l.dat"
    .size icudt78_dat, .-icudt78_dat
#else
    .section .rodata,"a",@progbits
    .globl icudt78_dat
    .type icudt78_dat, @object
    .p2align 4
icudt78_dat:
    .incbin "icudt78l.dat"
    .size icudt78_dat, .-icudt78_dat
#endif
