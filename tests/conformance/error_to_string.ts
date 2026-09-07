class ChildError extends Error {}
class CustomError extends Error {
 override toString(): string { return "custom:" + this.message; }
}
interface Stringable { toString(): string; }
function show(value: Stringable): string { return value.toString(); }
const plain = new Error("message");
console.log(plain.toString(), String(plain));
plain.name = "";
console.log(plain.toString(), String(plain));
plain.message = "";
console.log(JSON.stringify(plain.toString()), JSON.stringify(String(plain)));
plain.name = "Named";
console.log(plain.toString(), String(plain));
console.log(new ChildError("child").toString(), new TypeError("type").toString());
const custom: Error = new CustomError("first");
console.log(custom.toString(), String(custom), `${custom}`);
console.log(show(custom));
const bound = custom.toString.bind(custom);
custom.message = "second";
console.log(bound(), String([custom]));
class Plain { toString(): string { return "plain"; } }
function union(value: ChildError | Plain): string { return value.toString(); }
console.log(union(new ChildError("union")), union(new Plain()));
let total = 0;
for (let i = 0; i < 1000; i++) {
 const error = new ChildError("message" + String(i));
 error.name = i % 2 === 0 ? "" : "Named";
 total += error.toString().length + String(error).length;
}
console.log(total);

class NamedError extends Error {
 override get name(): string { return "Named"; }
 override get message(): string { return "accessor"; }
}
class LaterName extends NamedError {
 override get name(): string { return "Later"; }
}
const named: Error = new NamedError("stored");
const later: Error = new LaterName("stored");
console.log(named.toString(), String(named), later.toString(), String(later));
class MutatingName extends Error {
 override get name(): string { this.message = "changed"; return "Mutating"; }
}
console.log(new MutatingName("before").toString());

class ThrowingName extends Error {
 override get name(): string { throw new Error("name failed"); }
}
try {
 console.log(new ThrowingName("unused").toString());
} catch (error) {
 if (error instanceof Error) console.log(error.message);
}
