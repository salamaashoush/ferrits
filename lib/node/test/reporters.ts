// Node's `node:test/reporters` — built-in test stream reporters.

export interface TestEvent {
  type: string;
  data?: {
    name?: string;
    nesting?: number;
    testNumber?: number;
    todo?: string | boolean;
    skip?: string | boolean;
    message?: string;
    count?: number;
    details?: {
      duration_ms?: number;
      error?: unknown;
    };
  };
}

function escapeXml(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");
}

export async function* tap(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  yield "TAP version 13\n";
  let count = 0;
  for await (const event of source) {
    const data = event.data;
    const indent = "    ".repeat(data?.nesting ?? 0);
    if (event.type === "test:pass") {
      count++;
      const num = data?.testNumber ?? count;
      const name = data?.name ?? "";
      const directive = data?.skip ? " # SKIP" : data?.todo ? " # TODO" : "";
      yield `${indent}ok ${num} - ${name}${directive}\n`;
    } else if (event.type === "test:fail") {
      count++;
      const num = data?.testNumber ?? count;
      const name = data?.name ?? "";
      yield `${indent}not ok ${num} - ${name}\n`;
    } else if (event.type === "test:diagnostic") {
      yield `${indent}# ${data?.message ?? ""}\n`;
    } else if (event.type === "test:plan") {
      yield `${indent}1..${data?.count ?? count}\n`;
    }
  }
}

export async function* spec(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  for await (const event of source) {
    const data = event.data;
    const indent = "  ".repeat(data?.nesting ?? 0);
    if (event.type === "test:pass") {
      const ms = data?.details?.duration_ms;
      const dur = ms !== undefined ? ` (${ms.toFixed(3)}ms)` : "";
      yield `${indent}✔ ${data?.name ?? ""}${dur}\n`;
    } else if (event.type === "test:fail") {
      const ms = data?.details?.duration_ms;
      const dur = ms !== undefined ? ` (${ms.toFixed(3)}ms)` : "";
      yield `${indent}✖ ${data?.name ?? ""}${dur}\n`;
    } else if (event.type === "test:diagnostic") {
      yield `${indent}ℹ ${data?.message ?? ""}\n`;
    }
  }
}

export async function* dot(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  let col = 0;
  const failed: string[] = [];
  for await (const event of source) {
    if (event.type === "test:pass") {
      yield ".";
      col++;
    } else if (event.type === "test:fail") {
      yield "X";
      col++;
      if (event.data?.name) failed.push(event.data.name);
    }
    if (col >= 20) {
      yield "\n";
      col = 0;
    }
  }
  if (col > 0) yield "\n";
  if (failed.length > 0) {
    yield "\nFailed tests:\n\n";
    for (let i = 0; i < failed.length; i++) {
      yield `✖ ${failed[i]!}\n`;
    }
  }
}

export async function* junit(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  yield '<?xml version="1.0" encoding="utf-8"?>\n<testsuites>\n';
  for await (const event of source) {
    const data = event.data;
    const name = escapeXml(data?.name ?? "");
    const time = ((data?.details?.duration_ms ?? 0) / 1000).toFixed(6);
    if (event.type === "test:pass") {
      yield `\t<testcase name="${name}" time="${time}" classname="test"/>\n`;
    } else if (event.type === "test:fail") {
      const errMsg = escapeXml(String(data?.details?.error ?? "failed"));
      yield `\t<testcase name="${name}" time="${time}" classname="test">\n\t\t<failure message="${errMsg}"/>\n\t</testcase>\n`;
    }
  }
  yield "</testsuites>\n";
}

export async function* lcov(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  for await (const event of source) {
    if (event.type === "test:coverage") {
      yield "TN:\nend_of_record\n";
    }
  }
}

export async function* tree(source: AsyncIterable<TestEvent>): AsyncGenerator<string> {
  const failures: Array<{ name: string; error?: unknown }> = [];
  for await (const event of source) {
    const data = event.data;
    const indent = "  ".repeat(data?.nesting ?? 0);
    if (event.type === "test:start") {
      if (data?.name) {
        yield `${indent}▶ ${data.name}\n`;
      }
    } else if (event.type === "test:pass") {
      const ms = data?.details?.duration_ms;
      const dur = ms !== undefined ? ` (${ms}ms)` : "";
      const mark = data?.skip ? "⊘" : data?.todo ? "✎" : "✔";
      yield `${indent}${mark} ${data?.name ?? ""}${dur}\n`;
    } else if (event.type === "test:fail") {
      const ms = data?.details?.duration_ms;
      const dur = ms !== undefined ? ` (${ms}ms)` : "";
      const name = data?.name ?? "";
      yield `${indent}✖ ${name}${dur}\n`;
      if (data?.details?.error !== undefined) {
        yield `${indent}  ${String(data.details.error)}\n`;
      }
      failures.push({ name, error: data?.details?.error });
    } else if (event.type === "test:diagnostic") {
      yield `${indent}ℹ ${data?.message ?? ""}\n`;
    }
  }
  if (failures.length > 0) {
    yield "\n✖ Failed tests:\n\n";
    for (let i = 0; i < failures.length; i++) {
      yield `  - ${failures[i]!.name}\n`;
    }
  }
}

export default { tap, spec, dot, junit, lcov, tree };
