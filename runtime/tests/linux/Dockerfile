# The Linux half of the gate.
#
# Everything here is developed on macOS, so the epoll branch, the feature macros
# glibc needs and the link line all rot silently. This image compiles and runs
# the runtime the way Linux does.
#
# Debian rather than Alpine: glibc is what gets deployed, and musl hid a
# missing libc++abi behind a stack-protector relocation error that was not the
# real problem.
# Trixie rather than Bookworm: clang 14 there predates `-std=c23`, which the
# runtime is pinned to.
FROM debian:trixie-slim
# `g++` rather than a `libstdc++-N-dev`, and that is the same trap the clang
# note above is about: Debian names the headers after the compiler version, so
# pinning one dates the image. The metapackage always pulls whichever is
# current. clang is what compiles here and it reads those headers, which the
# URL parser needs: it is the one vendored unit that is C++.
#
# `libicu-dev` is what `intl.c` is: `Intl` is ICU4C bound directly, so the
# runtime does not link without it. The version here is Debian's rather than
# node's, which is fine for a compile-and-run check and is not fine for output:
# `NEXT-ICU.md` is why ICU is to be vendored.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      clang lld ca-certificates g++ libicu-dev \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /work
