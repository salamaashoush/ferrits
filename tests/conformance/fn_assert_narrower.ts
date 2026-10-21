// A function asserted to a signature taking fewer parameters and answering
// less is an adapter that leaves the rest `undefined` and checks the answer.
const all = (url: string, key?: string, multiple?: boolean): string | string[] | Record<string, string> | undefined => {
  if (multiple) return [url];
  return key ? `${url}:${key}` : { url };
};
const one: (url: string, key?: string) => string | undefined | Record<string, string> = all as (
  url: string,
  key?: string
) => string | undefined | Record<string, string>;
console.log(one("u", "k"), one("u"));
export {};
