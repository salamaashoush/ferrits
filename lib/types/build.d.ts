declare module "ferrits:build" {
  export namespace target {
    const arch: "x86_64" | "aarch64" | "wasm32";
    const os: "linux" | "macos" | "wasi" | "none";
    const environment: "native" | "browser" | "wasi";
    const abi: string;
    const vendor: string;
    const pointerWidth: 32 | 64;
    const endian: "little";
    const threads: boolean;
    function hasFeature(name: string): boolean;
  }
  export const debug: boolean;
  export function feature(name: string): boolean;
}

declare namespace Ferrits {
  const build: typeof import("ferrits:build");
}
