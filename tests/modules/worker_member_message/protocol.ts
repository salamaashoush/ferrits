// What the two threads say to each other. A question is one of two members
// told apart by `op`, and each end declares nothing of its own.
export type Ask = { op: "square"; n: number } | { op: "name"; text: string };
export type Question = Ask & { id: number };

export interface Answer {
  id: number;
  value: string;
}
