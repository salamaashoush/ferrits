// A record declared of one value type and handed to helpers declaring wider
// ones, which store arrays and nested records into it, as Hono's form parser
// does: every alias of it is the one object, read back as what was stored.
type Value = string | number;
type Flat = Record<string, Value>;
type All = Record<string, Value | Value[]>;

const addAll = (form: All, key: string, value: Value): void => {
  const held = form[key];
  if (held !== undefined) {
    if (Array.isArray(held)) {
      held.push(value);
    } else {
      form[key] = [held, value];
    }
  } else {
    form[key] = key.endsWith("[]") ? [value] : value;
  }
};

const nest = (form: Flat, key: string, value: Value): void => {
  let nested = form;
  const keys = key.split(".");
  keys.forEach((part, index) => {
    if (index === keys.length - 1) {
      nested[part] = value;
    } else {
      if (!nested[part] || typeof nested[part] !== "object") {
        nested[part] = Object.create(null);
      }
      nested = nested[part] as unknown as Flat;
    }
  });
};

const parse = (entries: [string, Value][], all: boolean, dot: boolean): Flat => {
  const form: Flat = Object.create(null);
  for (const [key, value] of entries) {
    if (all) addAll(form, key, value);
    else form[key] = value;
  }
  if (dot) {
    for (const [key, value] of Object.entries(form)) {
      if (key.includes(".")) {
        nest(form, key, value as Value);
        delete form[key];
      }
    }
  }
  return form;
};

const entries: [string, Value][] = [["name", "salama"], ["tag", "a"], ["tag", "b"], ["user.first", "salama"], ["user.last", "ashoush"]];
console.log(parse(entries, false, false));
console.log(parse(entries, true, false));
console.log(JSON.stringify(parse(entries, false, true)));
export {};
