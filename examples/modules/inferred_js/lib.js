// No annotations anywhere, because this is what `tsc` emits: it erases the
// types into the `.js` and re-declares only the exports into the `.d.ts`.
// `render` and `tag` are described next door; the four helpers under them are
// described nowhere at all, and what says what they take is the calls.

function label(field) {
  return field.long === undefined ? field.name : "--" + field.long;
}

function width(field, extra) {
  return label(field).length + extra;
}

function widest(fields, extra) {
  let n = 0;
  for (const f of fields) {
    const w = width(f, extra);
    if (w > n) {
      n = w;
    }
  }
  return n;
}

function prefix(s) {
  return "[" + s + "]";
}

export function render(fields, pad) {
  const n = widest(fields, pad);
  return fields.map((f) => label(f).padEnd(n, " ") + f.help).join("\n");
}

export function tag() {
  return prefix("info");
}
