// The messages both ends agree on, declared once and imported for their types
// by each.

/** One question, told apart by `op`. */
export type Asked =
  | { op: "manifest"; name: string; version: string }
  | { op: "pinned"; name: string; version: string }
  | { op: "pick"; spec: string; pinned?: string; options?: { deprecated?: boolean; limit: number } };

/** The same with the number its answer comes back under. */
export type Question = Asked & { id: number };

export interface Answer {
  id: number;
  found?: string;
  cached?: boolean;
  failed?: { message: string; code?: string };
}

export interface Part {
  name: string;
  data: Uint8Array[];
}

/** A job told apart by which property it has. */
export type Task = { whole: string; parts: number } | { part: Part } | { stop: true };

export interface Index {
  files: string[];
  total: number;
}
