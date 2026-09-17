const v = { id: 1, name: "n", nested: { id: 2, secret: "s", name: "m" }, list: [{ id: 3, secret: "t" }] };
console.log(JSON.stringify(v, ["id", "nested", "list"]));
console.log(JSON.stringify(v, ["name", "id"], 1));
console.log(JSON.stringify({ 1: "a", 2: "b", x: "c" }, [1, "x"] as (string | number)[]));
