// Properties a program attaches to an error: `Object.assign` onto a new one or
// onto one already made, and a store through `NodeJS.ErrnoException`. Each is
// there only where something set it, and reads as `undefined` elsewhere.
function fail(message: string, code: string): Error {
  return Object.assign(new Error(message), { code });
}

function retag(error: Error, code: string): Error {
  return Object.assign(error, { code, status: 3 });
}

function notFound(host: string): NodeJS.ErrnoException {
  const error = new Error(`getaddrinfo ENOTFOUND ${host}`) as NodeJS.ErrnoException;
  error.code = "ENOTFOUND";
  error.syscall = "getaddrinfo";
  return error;
}

const errors: Error[] = [fail("bad", "EBAD"), retag(new Error("again"), "EAGAIN"), notFound("example.com"), new Error("plain")];
for (const error of errors) {
  const code = (error as { code?: string }).code;
  console.log(error.message, code ?? "none", "code" in error, (error as { status?: number }).status);
  console.log(JSON.stringify(error));
}
try {
  throw fail("thrown", "ETHROWN");
} catch (error) {
  if ((error as { code?: string }).code === "ETHROWN") console.log("caught", (error as Error).message);
}
