/* tslint:disable */
/* eslint-disable */
/**
 * The `ReadableStreamType` enum.
 *
 * *This API requires the following crate features to be activated: `ReadableStreamType`*
 */

export type ReadableStreamType = "bytes";

export class IntoUnderlyingByteSource {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cancel(): void;
    pull(controller: ReadableByteStreamController): Promise<any>;
    start(controller: ReadableByteStreamController): void;
    readonly autoAllocateChunkSize: number;
    readonly type: ReadableStreamType;
}

declare class IntoUnderlyingByteSource2 {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cancel(): void;
    pull(controller: ReadableByteStreamController): Promise<any>;
    start(controller: ReadableByteStreamController): void;
    readonly autoAllocateChunkSize: number;
    readonly type: ReadableStreamType;
}
export type { IntoUnderlyingByteSource2 };

export class IntoUnderlyingSink {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    abort(reason: any): Promise<any>;
    close(): Promise<any>;
    write(chunk: any): Promise<any>;
}

declare class IntoUnderlyingSink2 {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    abort(reason: any): Promise<any>;
    close(): Promise<any>;
    write(chunk: any): Promise<any>;
}
export type { IntoUnderlyingSink2 };

export class IntoUnderlyingSource {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cancel(): void;
    pull(controller: ReadableStreamDefaultController): Promise<any>;
}

declare class IntoUnderlyingSource2 {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    cancel(): void;
    pull(controller: ReadableStreamDefaultController): Promise<any>;
}
export type { IntoUnderlyingSource2 };

/**
 * The edge fetch export: Leptos SSR and server functions in one wasm
 * module. The JavaScript glue in `netlify/edge-functions` imports this
 * symbol and forwards the platform's fetch event to it unchanged - both
 * sides speak the standard Fetch API, so the export signature is the
 * whole contract.
 *
 * Static assets never reach this handler in production: `netlify.toml`
 * publishes `target/site` to the CDN and the edge function declaration
 * excludes `/pkg/*`, so hydration files are answered before the isolate
 * is even consulted. The local validation harness mimics the same split.
 */
declare function fetch2(request: Request): Promise<Response>;
export { fetch2 as fetch }
