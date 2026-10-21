// Code node never loads: this file is reached only for its types.
export type Greeting = { to: string };
export const make = (proto: object): Greeting => Object.create(proto);
