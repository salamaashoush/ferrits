const source = Promise.withResolvers<any>();
const logical: Promise<boolean> = source.promise;
source.resolve("Salama");
console.log(await logical);
