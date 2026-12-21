// `node:trace_events` — pure TypeScript implementation of Node's Tracing API.

import { NodeTypeError, invalidArgType } from "./internal/errors.ts";

export interface CreateTracingOptions {
  categories: string[];
}

const activeCounts = new Map<string, number>();

export class Tracing {
  #categories: string[];
  #enabled = false;

  constructor(categories: string[]) {
    this.#categories = categories.slice();
  }

  get categories(): string {
    return this.#categories.join(",");
  }

  get enabled(): boolean {
    return this.#enabled;
  }

  enable(): void {
    if (this.#enabled) return;
    this.#enabled = true;
    for (let i = 0; i < this.#categories.length; i++) {
      const cat = this.#categories[i]!;
      const prev = activeCounts.get(cat) ?? 0;
      activeCounts.set(cat, prev + 1);
    }
  }

  disable(): void {
    if (!this.#enabled) return;
    this.#enabled = false;
    for (let i = 0; i < this.#categories.length; i++) {
      const cat = this.#categories[i]!;
      const prev = activeCounts.get(cat) ?? 0;
      if (prev <= 1) {
        activeCounts.delete(cat);
      } else {
        activeCounts.set(cat, prev - 1);
      }
    }
  }
}

export function createTracing(options: CreateTracingOptions): Tracing {
  if (options === null || options === undefined || typeof options !== "object") {
    throw invalidArgType("options", "object", options);
  }
  const cats = options.categories;
  if (!Array.isArray(cats)) {
    throw invalidArgType("options.categories", "Array", cats);
  }
  if (cats.length === 0) {
    throw new NodeTypeError("ERR_TRACE_EVENTS_CATEGORY_REQUIRED", "At least one category is required");
  }
  const unique: string[] = [];
  const seen = new Set<string>();
  for (let i = 0; i < cats.length; i++) {
    const c = cats[i];
    if (typeof c !== "string") {
      throw invalidArgType(`options.categories[${i}]`, "string", c);
    }
    if (!seen.has(c)) {
      seen.add(c);
      unique.push(c);
    }
  }
  return new Tracing(unique);
}

export function getEnabledCategories(): string | undefined {
  if (activeCounts.size === 0) return undefined;
  const list: string[] = [];
  for (const key of activeCounts.keys()) {
    list.push(key);
  }
  list.sort();
  return list.join(",");
}
