// `console.log` of a `Blob` and a `File`, which node prints as objects under
// the class's name with node's line-breaking: a `File`'s four fields run
// past the width and go one to a line.
console.log(new Blob(["abc"], { type: "x/y" }));
console.log(new File(["hello"], "a.txt", { type: "text/plain", lastModified: 1700000000000 }));
console.log([new Blob([] as string[])], { b: new Blob(["1"]) });
