// `let m = undefined` is typed by what is assigned to it, as `let m;` is,
// which is how Hono's basic-auth parser holds a match it may not make.
function credentials(header: string) {
  let match = undefined;
  try {
    match = /^(\w+):(\w+)$/.exec(header);
  } catch {}
  if (!match) return undefined;
  return { username: match[1], password: match[2] };
}

function size(n: number) {
  let label = null;
  if (n > 1) label = "many";
  return label ?? "one";
}

console.log(JSON.stringify(credentials("salama:ashoush")), credentials("ashoush"), size(2), size(1));
