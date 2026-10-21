import { Node as Plain } from "./plain.ts";
import { Node } from "./trie.ts";
const plain = new Plain();
console.log(plain.mark(3), plain.label);
const trie = new Node<[string, number]>();
trie.insert("x", ["salama", 1]);
trie.insert("x", ["ashoush", 2]);
console.log(trie.count("x"), trie.count("y"), trie.insert("y", ["c", 3]).name);
