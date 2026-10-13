// What a worker is handed at birth: strings, numbers, an array, a nested
// object, and two properties it may not have.
export interface Settings {
  prefix: string;
  repeat: number;
  tags: string[];
  limits: { min: number; max: number };
  loud?: boolean;
  note?: string;
}
