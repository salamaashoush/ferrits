// `Array.isArray` of a value typed as an array or nothing: the array type
// alone does not answer it, whether the value is there does.
interface Index {
  files: string[];
  sources?: string[];
}
function sources(index: Index | undefined, url?: string): string[] | undefined {
  const held = Array.isArray(index?.sources) ? index.sources : undefined;
  return url === undefined || held?.includes(url) ? held : [...(held ?? []), url];
}
const parsed = JSON.parse('{"files":[],"sources":["a"]}') as Index;
const maybe: number[] | null = Math.random() > 2 ? [1] : null;
console.log(sources(undefined, "u"), sources(parsed), sources(parsed, "a"), sources(parsed, "b"), sources({ files: [] }, "c"));
console.log(Array.isArray(maybe), Array.isArray(parsed.sources), Array.isArray(({ files: [] } as Index).sources));
export {};
