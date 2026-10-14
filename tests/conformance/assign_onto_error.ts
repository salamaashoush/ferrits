interface Answer {
  failed?: { message: string; code?: string; status?: number };
}
function fail(message: string, code: string, status?: number): Error {
  return Object.assign(new Error(message), { code, status });
}
function rebuild(failed: NonNullable<Answer["failed"]>): Error {
  const error = Object.assign(new Error(failed.message), {
    code: failed.code,
    status: failed.status,
  });
  return error;
}
const answer = JSON.parse('{"failed":{"message":"gone","code":"E404","status":404,"extra":true}}') as Answer;
const a = fail("boom", "EBOOM", 500);
const b = rebuild(answer.failed!);
const c = fail("plain", "EPLAIN");
for (const e of [a, b, c]) {
  const x = e as Error & { code?: string; status?: number };
  console.log(x.message, x.code, x.status, Object.keys(x), "status" in x);
}
