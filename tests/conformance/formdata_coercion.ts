// Web IDL conversion preserves null, rejects Symbols, and checks overloads.
const form = new FormData();
const n: any = 42;
const nil: any = null;
form.append(n, n);
form.append("null", nil);
console.log(form.get("42") === "42", form.get("null") === "null");
const blob = new Blob(["x"]);
form.append("filename", blob, nil);
const entry = form.get("filename");
if (entry instanceof File) console.log(entry.name === "null");
try { const symbol: any = Symbol("x"); form.append("symbol", symbol); console.log("bad symbol"); } catch { console.log("symbol rejected"); }
try { form.append("filename", n, undefined); console.log("bad overload"); } catch { console.log("overload rejected"); }
