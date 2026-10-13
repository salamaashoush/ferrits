// What a pool and its workers say to each other, and where a worker starts.
export interface Config {
  label: string;
  scale: number;
}

export type Ask = { op: "square"; n: number } | { op: "name"; text: string };
export type Question = Ask & { id: number };

export interface Answer {
  id: number;
  from: string;
  value: string;
}

export const workerFile = (): URL => new URL("./work.ts", import.meta.url);
