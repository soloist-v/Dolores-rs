declare module "*dolores_browser_wasm.js" {
  export default function init(input?: { module_or_path: string | URL | Uint8Array }): Promise<unknown>;
  export class Engine {
    constructor();
    free(): void;
    validate(operation: string): string;
    describe(operation: string): string;
    observe(document: string, operation: string): string;
    prepare(documentId: string, operation: string): string;
    actionability(state: string): string;
    key(chord: string): string;
  }
}
declare module "*config.js" { export const browserKind: "chrome" | "edge" | "firefox"; }
