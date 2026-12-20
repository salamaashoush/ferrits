declare module "ferrits:loop" {
  /** Wait for the next frame deadline (fractional milliseconds natively, rAF in browser). */
  export function frameGap(ms: number): Promise<void>;
  /** Pump the event loop for at most `ms` milliseconds (`0` = non-blocking drain). */
  export function pumpLoop(ms: number): void;
}
