type Conf = { host: string; port?: number };
function show(c: Conf): string { return `${c.host}:${c.port ?? 80}`; }
console.log(show({ host: "a" }), show({ host: "b", port: 1 }));
