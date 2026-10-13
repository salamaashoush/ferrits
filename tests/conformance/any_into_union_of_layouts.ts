// A function taking one of several object types, held where its parameter is
// `any`: the value arrives as whatever it is and the body reads it as the
// member it is. Each member is an object here rather than a value a tag of
// its own names, so which one arrived is asked of the value itself.
type Circle = { r: number };
type Rect = { w: number; h: number };
type Named = { name: string; tags: string[] };

const area = (s: Circle | Rect): string => ("r" in s ? `circle ${s.r}` : `rect ${s.w}x${s.h}`);
const loose: (s: any) => string = area;
const circle: Circle = { r: 2 };
const rect: Rect = { w: 3, h: 4 };
console.log(loose(circle), "|", loose(rect));

// Beside values that do have a tag of their own, and one that may be absent.
const show = (v: string | number | Named | undefined): string => {
  if (v === undefined) return "nothing";
  if (typeof v === "object") return `${v.name} [${v.tags.join(",")}]`;
  return `${typeof v} ${v}`;
};
const any: (v: any) => string = show;
const named: Named = { name: "n", tags: ["a", "b"] };
console.log(any("text"), "|", any(7), "|", any(named), "|", any(undefined));
export {};
