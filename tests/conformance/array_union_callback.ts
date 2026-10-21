// A method calling back per element on a union of arrays is one callback,
// typed against the union of the elements.
type Route = { path: string };
type ByIndex = [[string, Route], Record<string, number>][];
type ByName = [[string, Route], Record<string, string>][];

function routes(which: number): ByIndex | ByName {
  if (which === 0) return [[["h0", { path: "/a" }], { id: 0 }], [["h1", { path: "/b" }], { id: 1 }]];
  return [[["h2", { path: "/c" }], { name: "salama" }]];
}

for (const which of [0, 1]) {
  const matched = routes(which);
  console.log(matched.map(([[, route]]) => route.path));
  matched.forEach(([[handler]], i) => console.log(i, handler));
  console.log(matched.some(([[handler]]) => handler === "h1"));
  console.log(matched.filter(([[, route]]) => route.path !== "/a").length);
  console.log(matched.find(([[handler]]) => handler.startsWith("h"))?.[0][0]);
  console.log(matched.reduce((n, [[, route]]) => n + route.path.length, 0));
  console.log(matched.map((entry, i, all) => `${i}/${all.length}:${entry[0][1].path}`));
}
export {};
