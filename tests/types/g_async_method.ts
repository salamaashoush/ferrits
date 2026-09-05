class Fetcher {
  async twice(n: number): Promise<number> { return n * 2; }
}
async function main(): Promise<void> {
  console.log(await new Fetcher().twice(21));
}
main();
