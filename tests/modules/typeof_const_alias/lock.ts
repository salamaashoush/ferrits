export const FOREIGN = ["package-lock.json", "pnpm-lock.yaml", "bun.lock"] as const;
export type ForeignFile = (typeof FOREIGN)[number];
