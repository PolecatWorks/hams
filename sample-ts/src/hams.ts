import fs from 'node:fs';
import path from 'node:path';
import koffi from 'koffi';

function resolveLibHamsPath(): string {
    if (process.env.HAMS_LIB_PATH) {
        return process.env.HAMS_LIB_PATH;
    }
    const ext = process.platform === 'darwin' ? 'dylib' : 'so';
    const candidates = [
        path.resolve(__dirname, `../../../target/lib/libhams.${ext}`),
        path.resolve(__dirname, `../../../target/debug/libhams.${ext}`),
        path.resolve(__dirname, `../../target/lib/libhams.${ext}`),
        `libhams.${ext}`,
    ];
    for (const candidate of candidates) {
        if (candidate.startsWith(path.sep) && fs.existsSync(candidate)) {
            return candidate;
        }
    }
    return `libhams.${ext}`;
}

const lib = koffi.load(resolveLibHamsPath());

const RustStr = koffi.struct('RustStr', {
    ptr: 'void *',
    len: 'size_t',
});

const RustString = koffi.struct('RustString', {
    ptr: 'void *',
    cap: 'size_t',
    len: 'size_t',
});

const ExternCMetadata = koffi.struct('ExternCMetadata', {
    level: 'size_t',
    target: RustStr,
});

const ExternCRecord = koffi.struct('ExternCRecord', {
    metadata: ExternCMetadata,
    message: RustString,
    module_path: RustStr,
    file: RustStr,
    line: 'int64_t',
});

const EnabledCb = koffi.proto('bool EnabledCb(ExternCMetadata)');
const LogCb = koffi.proto('void LogCb(const ExternCRecord *)');
const FlushCb = koffi.proto('void FlushCb(void)');
const CustomCheckCb = koffi.proto('int32_t CustomCheckCb(const void *)');
const CustomFreeCb = koffi.proto('void CustomFreeCb(void *)');

const LogParam = koffi.struct('LogParam', {
    enabled: koffi.pointer(EnabledCb),
    log: koffi.pointer(LogCb),
    flush: koffi.pointer(FlushCb),
    level: 'size_t',
});

export const ExternCLevelFilter = {
    Off: 0,
    Error: 1,
    Warn: 2,
    Info: 3,
    Debug: 4,
    Trace: 5,
} as const;

const raw = {
    hams_version: lib.func('void * hams_version(void)'),
    hams_version_free: lib.func('void hams_version_free(void *)'),
    hams_last_error_length: lib.func('int hams_last_error_length(void)'),
    hams_last_error_message: lib.func('int hams_last_error_message(uint8_t *, int)'),
    hams_clear_last_error: lib.func('void hams_clear_last_error(void)'),
    hams_logger_init: lib.func('int32_t hams_logger_init(LogParam)'),
    hams_new: lib.func('void * hams_new(const char *, const char *, const char *)'),
    hams_free: lib.func('int32_t hams_free(void *)'),
    hams_start: lib.func('int32_t hams_start(void *)'),
    hams_drain: lib.func('int32_t hams_drain(void *)'),
    hams_is_draining: lib.func('int32_t hams_is_draining(void *)'),
    hams_bound_port: lib.func('int32_t hams_bound_port(void *)'),
    hams_stop: lib.func('int32_t hams_stop(void *)'),
    hams_alive_insert: lib.func('int32_t hams_alive_insert(void *, void *)'),
    hams_alive_insert_with_options: lib.func(
        'int32_t hams_alive_insert_with_options(void *, void *, uint64_t, uint64_t)',
    ),
    hams_ready_insert: lib.func('int32_t hams_ready_insert(void *, void *)'),
    hams_ready_insert_with_options: lib.func(
        'int32_t hams_ready_insert_with_options(void *, void *, uint64_t, uint64_t)',
    ),
    hams_startup_insert: lib.func('int32_t hams_startup_insert(void *, void *)'),
    hams_startup_insert_with_options: lib.func(
        'int32_t hams_startup_insert_with_options(void *, void *, uint64_t, uint64_t)',
    ),
    probe_manual_new: lib.func('void * probe_manual_new(const char *, bool)'),
    probe_manual_free: lib.func('int32_t probe_manual_free(void *)'),
    probe_manual_boxed: lib.func('void * probe_manual_boxed(void *)'),
    probe_manual_enable: lib.func('int32_t probe_manual_enable(void *)'),
    probe_manual_disable: lib.func('int32_t probe_manual_disable(void *)'),
    probe_manual_toggle: lib.func('int32_t probe_manual_toggle(void *)'),
    probe_manual_check: lib.func('int32_t probe_manual_check(void *)'),
    probe_kick_new: lib.func('void * probe_kick_new(const char *, uint64_t)'),
    probe_kick_free: lib.func('int32_t probe_kick_free(void *)'),
    probe_kick_boxed: lib.func('void * probe_kick_boxed(void *)'),
    probe_kick_kick: lib.func('int32_t probe_kick_kick(void *)'),
    probe_custom_new: lib.func('void * probe_custom_new(const char *, CustomCheckCb *, CustomFreeCb *, void *)'),
    probe_custom_free: lib.func('int32_t probe_custom_free(void *)'),
    probe_custom_boxed: lib.func('void * probe_custom_boxed(void *)'),
    probe_free: lib.func('int32_t probe_free(void *)'),
};

export interface LogRecord {
    level: number;
    modulePath: string;
    message: string;
}

function decodeRustSlice(ptr: unknown, len: number | bigint, fallback = ''): string {
    const byteLen = Number(len);
    if (!ptr || byteLen <= 0) {
        return fallback;
    }
    const bytes = koffi.decode(ptr, 'uint8_t', byteLen) as Uint8Array;
    return Buffer.from(bytes).toString('utf8');
}

// Keep registered FFI callbacks pinned for process lifetime because libhams stores a global logger.
let loggerInitialized = false;
let pinnedCallbacks: unknown[] = [];
let activeLogSink: (record: LogRecord) => void = (record) => {
    console.log(`Node Log(${record.modulePath}): ${record.message}`);
};

export function initLogger(
    onLog?: (record: LogRecord) => void,
    level: number = ExternCLevelFilter.Info,
): void {
    if (onLog) {
        activeLogSink = onLog;
    }
    if (loggerInitialized) {
        return;
    }

    const enabledPtr = koffi.register(() => true, koffi.pointer(EnabledCb));
    const logPtr = koffi.register((recordPtr: unknown) => {
        if (!recordPtr) {
            return;
        }
        const record = koffi.decode(recordPtr, ExternCRecord) as {
            metadata: { level: number | bigint };
            module_path: { ptr: unknown; len: number | bigint };
            message: { ptr: unknown; len: number | bigint };
        };
        activeLogSink({
            level: Number(record.metadata.level),
            modulePath: decodeRustSlice(record.module_path.ptr, record.module_path.len, '<unknown>'),
            message: decodeRustSlice(record.message.ptr, record.message.len, ''),
        });
    }, koffi.pointer(LogCb));
    const flushPtr = koffi.register(() => {
        // stdout is line-buffered in Node.js
    }, koffi.pointer(FlushCb));

    pinnedCallbacks = [enabledPtr, logPtr, flushPtr];

    const rc: number = raw.hams_logger_init({
        enabled: enabledPtr,
        log: logPtr,
        flush: flushPtr,
        level,
    });
    if (rc !== 1) {
        throw new Error(`hams_logger_init failed: ${readLastError()}`);
    }
    loggerInitialized = true;
}

export function readLastError(): string {
    const len: number = raw.hams_last_error_length();
    if (len <= 0) {
        return '';
    }
    const buf = Buffer.alloc(len);
    const written: number = raw.hams_last_error_message(buf, len);
    raw.hams_clear_last_error();
    if (written <= 0) {
        return '';
    }
    const end = buf[written - 1] === 0 ? written - 1 : written;
    return buf.subarray(0, end).toString('utf8');
}

export function hamsVersion(): string {
    const ptr = raw.hams_version();
    if (!ptr) {
        throw new Error(`hams_version failed: ${readLastError()}`);
    }
    try {
        return koffi.decode(ptr, 'char', -1) as string;
    } finally {
        raw.hams_version_free(ptr);
    }
}

export class ManualProbe {
    private ptr: unknown;

    constructor(name: string, initialCheck: boolean) {
        const ptr = raw.probe_manual_new(name, initialCheck);
        if (!ptr) {
            throw new Error(`probe_manual_new failed: ${readLastError()}`);
        }
        this.ptr = ptr;
    }

    enable(): void {
        if (raw.probe_manual_enable(this.ptr) !== 1) {
            throw new Error(`probe_manual_enable failed: ${readLastError()}`);
        }
    }

    disable(): void {
        if (raw.probe_manual_disable(this.ptr) !== 1) {
            throw new Error(`probe_manual_disable failed: ${readLastError()}`);
        }
    }

    toggle(): void {
        if (raw.probe_manual_toggle(this.ptr) !== 1) {
            throw new Error(`probe_manual_toggle failed: ${readLastError()}`);
        }
    }

    check(): boolean {
        const rc: number = raw.probe_manual_check(this.ptr);
        if (rc < 0) {
            throw new Error(`probe_manual_check failed: ${readLastError()}`);
        }
        return rc === 1;
    }

    boxed(): unknown {
        const boxed = raw.probe_manual_boxed(this.ptr);
        if (!boxed) {
            throw new Error(`probe_manual_boxed failed: ${readLastError()}`);
        }
        return boxed;
    }

    free(): void {
        if (!this.ptr) {
            return;
        }
        const rc: number = raw.probe_manual_free(this.ptr);
        this.ptr = null;
        if (rc !== 1) {
            throw new Error(`probe_manual_free failed: ${readLastError()}`);
        }
    }
}

export class KickProbe {
    private ptr: unknown;

    constructor(name: string, marginMs: number) {
        const ptr = raw.probe_kick_new(name, marginMs);
        if (!ptr) {
            throw new Error(`probe_kick_new failed: ${readLastError()}`);
        }
        this.ptr = ptr;
    }

    kick(): void {
        if (raw.probe_kick_kick(this.ptr) !== 1) {
            throw new Error(`probe_kick_kick failed: ${readLastError()}`);
        }
    }

    boxed(): unknown {
        const boxed = raw.probe_kick_boxed(this.ptr);
        if (!boxed) {
            throw new Error(`probe_kick_boxed failed: ${readLastError()}`);
        }
        return boxed;
    }

    free(): void {
        if (!this.ptr) {
            return;
        }
        const rc: number = raw.probe_kick_free(this.ptr);
        this.ptr = null;
        if (rc !== 1) {
            throw new Error(`probe_kick_free failed: ${readLastError()}`);
        }
    }
}

export class CustomProbe {
    private ptr: unknown;
    private checkCbPtr: ReturnType<typeof koffi.register> | null;

    constructor(name: string, checkFn: () => boolean) {
        const checkCbPtr = koffi.register(
            (_state: unknown) => (checkFn() ? 1 : 0),
            koffi.pointer(CustomCheckCb),
        );
        const ptr = raw.probe_custom_new(name, checkCbPtr, null, null);
        if (!ptr) {
            koffi.unregister(checkCbPtr);
            this.checkCbPtr = null;
            throw new Error(`probe_custom_new failed: ${readLastError()}`);
        }
        this.checkCbPtr = checkCbPtr;
        this.ptr = ptr;
    }

    boxed(): unknown {
        const boxed = raw.probe_custom_boxed(this.ptr);
        if (!boxed) {
            throw new Error(`probe_custom_boxed failed: ${readLastError()}`);
        }
        return boxed;
    }

    /**
     * Free the native CustomProbe handle while keeping the JS callback pinned until `hams.free()` finishes.
     */
    freeHandle(): void {
        if (!this.ptr) {
            return;
        }
        const rc: number = raw.probe_custom_free(this.ptr);
        this.ptr = null;
        if (rc !== 1) {
            throw new Error(`probe_custom_free failed: ${readLastError()}`);
        }
    }

    /**
     * Release any remaining native handle and unregister the JS callback (call after `hams.free()`).
     */
    free(): void {
        try {
            this.freeHandle();
        } finally {
            if (this.checkCbPtr) {
                koffi.unregister(this.checkCbPtr);
                this.checkCbPtr = null;
            }
        }
    }
}

export class Hams {
    private ptr: unknown;
    private started = false;

    constructor(name: string, version: string, address: string) {
        const ptr = raw.hams_new(name, version, address);
        if (!ptr) {
            throw new Error(`hams_new failed: ${readLastError()}`);
        }
        this.ptr = ptr;
    }

    insertAlive(boxedProbe: unknown): void {
        if (raw.hams_alive_insert(this.ptr, boxedProbe) !== 1) {
            throw new Error(`hams_alive_insert failed: ${readLastError()}`);
        }
    }

    insertAliveWithOptions(boxedProbe: unknown, timeoutMs = 0, cacheTtlMs = 0): void {
        if (raw.hams_alive_insert_with_options(this.ptr, boxedProbe, timeoutMs, cacheTtlMs) !== 1) {
            throw new Error(`hams_alive_insert_with_options failed: ${readLastError()}`);
        }
    }

    insertReady(boxedProbe: unknown): void {
        if (raw.hams_ready_insert(this.ptr, boxedProbe) !== 1) {
            throw new Error(`hams_ready_insert failed: ${readLastError()}`);
        }
    }

    insertReadyWithOptions(boxedProbe: unknown, timeoutMs = 0, cacheTtlMs = 0): void {
        if (raw.hams_ready_insert_with_options(this.ptr, boxedProbe, timeoutMs, cacheTtlMs) !== 1) {
            throw new Error(`hams_ready_insert_with_options failed: ${readLastError()}`);
        }
    }

    insertStartup(boxedProbe: unknown): void {
        if (raw.hams_startup_insert(this.ptr, boxedProbe) !== 1) {
            throw new Error(`hams_startup_insert failed: ${readLastError()}`);
        }
    }

    insertStartupWithOptions(boxedProbe: unknown, timeoutMs = 0, cacheTtlMs = 0): void {
        if (raw.hams_startup_insert_with_options(this.ptr, boxedProbe, timeoutMs, cacheTtlMs) !== 1) {
            throw new Error(`hams_startup_insert_with_options failed: ${readLastError()}`);
        }
    }

    /**
     * Start HaMS asynchronously so the Node.js event loop stays unblocked to service
     * cross-thread ffi-log2 callbacks emitted by the background Tokio thread while binding.
     */
    async start(): Promise<void> {
        const rc = await new Promise<number>((resolve, reject) => {
            raw.hams_start.async(this.ptr, (err: Error | null, res: number) => {
                if (err) {
                    reject(err);
                } else {
                    resolve(res);
                }
            });
        });
        if (rc !== 1) {
            throw new Error(`hams_start failed: ${readLastError()}`);
        }
        this.started = true;
    }

    drain(): void {
        if (raw.hams_drain(this.ptr) !== 1) {
            throw new Error(`hams_drain failed: ${readLastError()}`);
        }
    }

    isDraining(): boolean {
        const rc: number = raw.hams_is_draining(this.ptr);
        if (rc < 0) {
            throw new Error(`hams_is_draining failed: ${readLastError()}`);
        }
        return rc === 1;
    }

    boundPort(): number | null {
        const rc: number = raw.hams_bound_port(this.ptr);
        if (rc < 0) {
            throw new Error(`hams_bound_port failed: ${readLastError()}`);
        }
        return rc === 0 ? null : rc;
    }

    /**
     * Stop HaMS asynchronously so the Node.js event loop stays unblocked to service
     * cross-thread ffi-log2 callbacks emitted by the background Tokio thread during shutdown.
     */
    async stop(): Promise<void> {
        if (!this.started) {
            return;
        }
        const rc = await new Promise<number>((resolve, reject) => {
            raw.hams_stop.async(this.ptr, (err: Error | null, res: number) => {
                if (err) {
                    reject(err);
                } else {
                    resolve(res);
                }
            });
        });
        this.started = false;
        if (rc !== 1) {
            throw new Error(`hams_stop failed: ${readLastError()}`);
        }
    }

    async free(): Promise<void> {
        if (!this.ptr) {
            return;
        }
        await this.stop();
        const rc: number = raw.hams_free(this.ptr);
        this.ptr = null;
        if (rc !== 1) {
            throw new Error(`hams_free failed: ${readLastError()}`);
        }
    }
}
