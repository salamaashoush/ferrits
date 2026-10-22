// A program's own class is what its name means on the right of `instanceof`,
// even where a builtin has that name: this `Server` is not `net.Server`, and
// this `Response` is not fetch's. A module, as a program that shadows a
// global has to be.
export {};

class Base {}
class Server extends Base {}
class Response extends Base {}
class Socket extends Base {}

const values: Base[] = [new Server(), new Response(), new Socket(), new Base()];
for (const v of values) {
  console.log(v instanceof Server, v instanceof Response, v instanceof Socket, v instanceof Base);
}
