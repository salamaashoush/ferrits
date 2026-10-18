import type { ProgramLifetime } from "@scriptc/types";

export class Node implements ProgramLifetime {
  parent: Node | undefined = undefined;
  kids: Node[] = [];
  readonly name: string;
  constructor(name: string) { this.name = name; }
}

export class Leaf extends Node {
  weight = 7;
}

export class Tag implements ProgramLifetime {
  readonly label: string;
  constructor(label: string) { this.label = label; }
}
