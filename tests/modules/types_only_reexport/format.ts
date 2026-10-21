const _quote = (name: string, value: string): string => `${name}="${value}"`;
export const quote = <Name extends string>(name: Name, value: string): string => _quote(name, value);
