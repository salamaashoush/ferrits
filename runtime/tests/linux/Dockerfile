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
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      clang lld ca-certificates \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /work
