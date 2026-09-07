interface Entry { hidden: string; }
interface Visible { value: number; }
export { Visible as Entry };
export type Local = Entry;

type Tree<T> = { value: T; children: Tree<T>[] };
export { Tree as Renamed };
