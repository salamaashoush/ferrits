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
# No `libicu-dev`. `Intl` is ICU4C and the copy it is, is vendored, so this
# compiles the same 456 units the compiler does rather than linking whichever
# version Debian is on. That is the whole point of vendoring it: a program's
# output stopped being a function of the machine that built it.
#
# The X11 and GL headers, because `ferrits:raylib` is raylib bound whole and its
# units include them: they compile here as they do on the host and link
# nowhere in this gate, no test opening a window.
#
# clang from apt.llvm.org's current stable rather than Debian's, for the same
# reason: Trixie's is 19, which still calls a C23 enumerator past `int` a
# pedantic error, and libva's and openh264's headers both have one. `llvm.sh`
# with no version installs whichever release is stable, so this follows the
# compiler the runtime is written against instead of dating the image again.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates wget gnupg lsb-release g++ \
      libx11-dev libxrandr-dev libxinerama-dev libxcursor-dev libxi-dev libgl-dev \
 && wget -qO /tmp/llvm.sh https://apt.llvm.org/llvm.sh \
 && bash /tmp/llvm.sh \
 && v=$(ls /usr/bin/clang-[0-9]* | sed 's/.*clang-//' | sort -n | tail -1) \
 && ln -sf /usr/bin/clang-$v /usr/local/bin/clang \
 && ln -sf /usr/bin/clang++-$v /usr/local/bin/clang++ \
 && ln -sf /usr/bin/ld.lld-$v /usr/local/bin/ld.lld \
 && rm -rf /var/lib/apt/lists/* /tmp/llvm.sh
WORKDIR /work
