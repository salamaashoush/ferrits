export function route(path: string): string {
  route.hits += 1;
  return route.prefix + path;
}
route.prefix = "/api";
route.hits = 0;

export const tagged = (s: string): string => `<${tagged.tag}>${s}</${tagged.tag}>`;
tagged.tag = "b";
