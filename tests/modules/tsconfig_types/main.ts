// `compilerOptions.types` names packages whose declarations are in scope
// everywhere, without an import. Nothing else brings them in: they are
// declared rather than exported, so no specifier names them, and a program
// reaching one had no way to say so.
//
// `typeRoots` says where to look, and both roots here are used: one is the
// conventional `node_modules/@types` and one is the project's own directory of
// ambient declarations.
//
// Only the packages `types` lists. TypeScript's default is every package under
// every root, which for a real `node_modules` is hundreds of declaration files
// on every compile and a flood of refusals for surfaces nothing asked about.
// Reading the written list costs a name that stays unknown, which is a refusal
// rather than a wrong answer.

const env: AcmeEnv = { region: "eu-west-1", retries: 3 };
const tag: AcmeTag = { name: "release" };

function describe(e: AcmeEnv, t: AcmeTag): string {
  return t.name + "@" + e.region + "/" + e.retries;
}

console.log(describe(env, tag));
