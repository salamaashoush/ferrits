// ferrits-refuses: this statement is outside the supported subset
//
// Namespace merging, and the namespace itself is what is refused. node cannot
// run one either: `ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX`, a namespace declaration
// not being something type stripping can erase. bun runs it.
namespace N {
  export const a = 1;
}
namespace N {
  export const b = 2;
}

console.log(N.a + N.b);
