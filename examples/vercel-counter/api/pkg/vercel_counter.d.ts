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
 * module. The JavaScript glue in `api/` imports this
 * symbol and forwards the platform's fetch event to it unchanged - both
 * sides speak the standard Fetch API, so the export signature is the
 * whole contract.
 *
 * Static assets never reach this handler in production: `vercel.json`
 * routes `/pkg/*` to the CDN to the CDN and the edge function declaration
 * serves hydration files from the CDN before the isolate is even consulted. The local validation harness mimics the same split.
 */
declare function fetch2(request: Request): Promise<Response>;
export { fetch2 as fetch }

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_intounderlyingbytesource2_free: (a: number, b: number) => void;
    readonly __wbg_intounderlyingbytesource_free: (a: number, b: number) => void;
    readonly __wbg_intounderlyingsink2_free: (a: number, b: number) => void;
    readonly __wbg_intounderlyingsink_free: (a: number, b: number) => void;
    readonly __wbg_intounderlyingsource2_free: (a: number, b: number) => void;
    readonly __wbg_intounderlyingsource_free: (a: number, b: number) => void;
    readonly fetch: (a: any) => any;
    readonly intounderlyingbytesource2_autoAllocateChunkSize: (a: number) => number;
    readonly intounderlyingbytesource2_cancel: (a: number) => void;
    readonly intounderlyingbytesource2_pull: (a: number, b: any) => any;
    readonly intounderlyingbytesource2_start: (a: number, b: any) => void;
    readonly intounderlyingbytesource2_type: (a: number) => number;
    readonly intounderlyingbytesource_autoAllocateChunkSize: (a: number) => number;
    readonly intounderlyingbytesource_cancel: (a: number) => void;
    readonly intounderlyingbytesource_pull: (a: number, b: any) => any;
    readonly intounderlyingbytesource_start: (a: number, b: any) => void;
    readonly intounderlyingbytesource_type: (a: number) => number;
    readonly intounderlyingsink2_abort: (a: number, b: any) => any;
    readonly intounderlyingsink2_close: (a: number) => any;
    readonly intounderlyingsink2_write: (a: number, b: any) => any;
    readonly intounderlyingsink_abort: (a: number, b: any) => any;
    readonly intounderlyingsink_close: (a: number) => any;
    readonly intounderlyingsink_write: (a: number, b: any) => any;
    readonly intounderlyingsource2_cancel: (a: number) => void;
    readonly intounderlyingsource2_pull: (a: number, b: any) => any;
    readonly intounderlyingsource_cancel: (a: number) => void;
    readonly intounderlyingsource_pull: (a: number, b: any) => any;
    readonly wasm_bindgen_f2908fac809ef800___convert__closures_____invoke___js_sys_cd0bedf2803188c___Function_fn_wasm_bindgen_f2908fac809ef800___JsValue_____wasm_bindgen_f2908fac809ef800___sys__Undefined___js_sys_cd0bedf2803188c___Function_fn_wasm_bindgen_f2908fac809ef800___JsValue_____wasm_bindgen_f2908fac809ef800___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_f2908fac809ef800___convert__closures_____invoke___wasm_bindgen_f2908fac809ef800___JsValue__core_608f92abc48d28da___result__Result_____wasm_bindgen_f2908fac809ef800___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f2908fac809ef800___convert__closures_____invoke___wasm_bindgen_f2908fac809ef800___JsValue______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f2908fac809ef800___convert__closures_____invoke___wasm_bindgen_f2908fac809ef800___JsValue______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f2908fac809ef800___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly __wbindgen_malloc_command_export: (a: number, b: number) => number;
    readonly __wbindgen_realloc_command_export: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free_command_export: (a: number, b: number, c: number) => void;
    readonly __wbindgen_exn_store_command_export: (a: number) => void;
    readonly __externref_table_alloc_command_export: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_destroy_closure_command_export: (a: number, b: number) => void;
    readonly __externref_table_dealloc_command_export: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
