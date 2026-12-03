// Animation frame scheduling globals (`requestAnimationFrame` / `cancelAnimationFrame`),
// matching the WHATWG HTML `AnimationFrameProvider` surface.
//
// Loaded only when a program references `requestAnimationFrame`,
// `cancelAnimationFrame`, or `FrameRequestCallback` as an unresolved global,
// so CLI and server programs link none of it.

const rafTimers = new Map<number, ReturnType<typeof setTimeout>>();
let nextRafId = 1;

export type FrameRequestCallback = (time: number) => void;

export function requestAnimationFrame(callback: FrameRequestCallback): number {
  const id = nextRafId++;
  const timer = setTimeout(() => {
    rafTimers.delete(id);
    callback(performance.now());
  }, 16);
  rafTimers.set(id, timer);
  return id;
}

export function cancelAnimationFrame(handle: number): void {
  const timer = rafTimers.get(handle);
  if (timer !== undefined) {
    rafTimers.delete(handle);
    clearTimeout(timer);
  }
}
