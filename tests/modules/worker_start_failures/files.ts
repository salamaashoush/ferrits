// The files a worker here may be started on, each as a value.
export const quiet = (): URL => new URL("./quiet.ts", import.meta.url);
export const throws = (): URL => new URL("./throws.ts", import.meta.url);
