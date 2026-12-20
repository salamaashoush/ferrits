// Standard Web/DOM ambient runtime globals for native AOT builds.
//
// Loaded only when a program references one of these names as an unresolved
// global (never loaded by CLI/server programs or when explicitly imported
// from `ferrits:dom`). Only runtime globals absent from `lib.dom.d.ts` value
// bindings are exported here so `lib.dom.d.ts` interfaces (`WebGLRenderingContext`,
// `WebGL2RenderingContext`, `HTMLCanvasElement`, `SVGElement`, etc.) remain intact.

export class Image extends EventTarget {
  complete: boolean = false;
  crossOrigin: string | null = null;
  currentSrc: string = "";
  width: number = 0;
  height: number = 0;
  naturalWidth: number = 0;
  naturalHeight: number = 0;
  src: string = "";
  onload: ((ev: any) => any) | null = null;
  onerror: ((ev: any) => any) | null = null;

  constructor(width?: number, height?: number) {
    super();
    if (width !== undefined) this.width = width;
    if (height !== undefined) this.height = height;
  }

  decode(): Promise<void> {
    return Promise.reject(new Error("HTML Image decoding is not available in native mode"));
  }

  remove(): void {}
}

export class DOMParser {
  parseFromString(_str: string, _type: string): any {
    throw new Error("DOMParser is not available in native mode");
  }
}

export class FileReader {
  result: any = null;
  readyState: number = 0;
  error: any = null;
  onload: ((ev: any) => any) | null = null;
  onerror: ((ev: any) => any) | null = null;
  onloadend: ((ev: any) => any) | null = null;
  readAsDataURL(_blob: any): void {
    throw new Error("FileReader is not available in native mode");
  }
  readAsArrayBuffer(_blob: any): void {
    throw new Error("FileReader is not available in native mode");
  }
  readAsText(_blob: any, _encoding?: string): void {
    throw new Error("FileReader is not available in native mode");
  }
  abort(): void {}
}

export const WebGLRenderingContext: any = null;

export const document = {
  baseURI: "",
  fonts: null as any,
  body: {
    appendChild<T>(node: T): T {
      return node;
    },
    removeChild<T>(node: T): T {
      return node;
    },
    contains(_node: any): boolean {
      return false;
    },
  },
  head: {
    appendChild<T>(node: T): T {
      return node;
    },
    removeChild<T>(node: T): T {
      return node;
    },
  },
  createElement(_tagName: string): any {
    throw new Error("document.createElement is not available in native mode");
  },
  createElementNS(_namespaceURI: string | null, _qualifiedName: string): any {
    throw new Error("document.createElementNS is not available in native mode");
  },
  getElementById(_id: string): any {
    return null;
  },
  querySelector(_selector: string): any {
    return null;
  },
  querySelectorAll(_selector: string): any[] {
    return [];
  },
  addEventListener(_type: string, _listener: any, _options?: any): void {},
  removeEventListener(_type: string, _listener: any, _options?: any): void {},
};

export const window = {
  location: {
    href: "",
    origin: "",
    protocol: "",
    host: "",
    hostname: "",
    port: "",
    pathname: "",
    search: "",
    hash: "",
  },
  devicePixelRatio: 1,
  innerWidth: 0,
  innerHeight: 0,
  document,
  addEventListener(_type: string, _listener: any, _options?: any): void {},
  removeEventListener(_type: string, _listener: any, _options?: any): void {},
};
