import type { Arguments, CommandBuilder } from 'yargs';

import ffi from 'ffi-napi';
import ref from 'ref-napi';
const StructType = require('ref-struct-di')(ref);

type Options = {};

export const command: string = 'start';
export const desc: string = 'Start hams based service';

export const builder: CommandBuilder<Options, Options> = (yargs) => yargs;

const U8Ptr = ref.refType(ref.types.uint8);

const RustString = StructType({
    ptr: U8Ptr,
    cap: ref.types.size_t,
    len: ref.types.size_t,
});

const RustStr = StructType({
    ptr: U8Ptr,
    len: ref.types.size_t,
});

const ExternCMetadata = StructType({
    level: ref.types.size_t,
    target: RustStr,
});

const ExternCRecord = StructType({
    metadata: ExternCMetadata,
    message: RustString,
    module_path: RustStr,
    file: RustStr,
    line: ref.types.int64,
});

const ExternCRecordPtr = ref.refType(ExternCRecord);

const LogParam = StructType({
    enabled: ffi.Function('bool', [ExternCMetadata]),
    log: ffi.Function('void', [ExternCRecordPtr]),
    flush: ffi.Function('void', []),
    level: ref.types.size_t,
});

const ExternCLevelFilter_Info = 3;

function readRustSlice(ptr: Buffer, len: number | bigint, fallback = ''): string {
    const byteLen = Number(len);
    if (!ptr || ref.isNull(ptr) || byteLen <= 0) {
        return fallback;
    }
    return ref.reinterpret(ptr, byteLen, 0).toString('utf8');
}

export const handler = (_argv: Arguments<Options>): void => {
    const ffilib = ffi.Library('libhams', {
        hams_version: ['pointer', []],
        hams_version_free: ['void', ['pointer']],
        hams_last_error_length: ['int', []],
        hams_last_error_message: ['int', ['pointer', 'int']],
        hams_clear_last_error: ['void', []],
        hams_logger_init: ['int32', [LogParam]],
        hams_new: ['pointer', ['string', 'string', 'string', 'bool']],
        hams_free: ['int32', ['pointer']],
        hams_start: ['int32', ['pointer']],
        hams_stop: ['int32', ['pointer']],
        hams_alive_insert: ['int32', ['pointer', 'pointer']],
        hams_ready_insert: ['int32', ['pointer', 'pointer']],
        hams_startup_insert: ['int32', ['pointer', 'pointer']],
        probe_manual_new: ['pointer', ['string', 'bool']],
        probe_manual_free: ['int32', ['pointer']],
        probe_manual_boxed: ['pointer', ['pointer']],
        probe_manual_enable: ['int32', ['pointer']],
        probe_manual_disable: ['int32', ['pointer']],
        probe_manual_check: ['int32', ['pointer']],
        probe_kick_new: ['pointer', ['string', 'uint64']],
        probe_kick_free: ['int32', ['pointer']],
        probe_kick_boxed: ['pointer', ['pointer']],
        probe_kick_kick: ['int32', ['pointer']],
        probe_free: ['int32', ['pointer']],
    });

    const readLastError = (): string => {
        const len: number = ffilib.hams_last_error_length();
        if (len <= 0) {
            return 'no last error recorded';
        }
        const buf = Buffer.alloc(len);
        const written: number = ffilib.hams_last_error_message(buf, len);
        ffilib.hams_clear_last_error();
        if (written <= 0) {
            return `failed to read last error (${written})`;
        }
        return ref.readCString(buf, 0);
    };

    const c_log_enabled = ffi.Callback('bool', [ExternCMetadata], (_metadata: any) => {
        return true;
    });

    const c_log_log = ffi.Callback('void', [ExternCRecordPtr], (recordPtr: any) => {
        if (!recordPtr || ref.isNull(recordPtr)) {
            return;
        }
        const record: typeof ExternCRecord = recordPtr.deref();
        const loc = readRustSlice(record.module_path.ptr, record.module_path.len, '<unknown>');
        const message = readRustSlice(record.message.ptr, record.message.len, '');
        console.log(`Node Log(${loc}): ${message}`);
    });

    const c_log_flush = ffi.Callback('void', [], () => {
        // stdout is line-buffered in Node.js
    });

    const myLog = new LogParam({
        enabled: c_log_enabled,
        log: c_log_log,
        flush: c_log_flush,
        level: ExternCLevelFilter_Info,
    });

    // Pass LogParam by value to match: int32_t hams_logger_init(LogParam param)
    const logReply: number = ffilib.hams_logger_init(myLog);
    if (logReply !== 1) {
        throw new Error(`hams_logger_init failed: ${readLastError()}`);
    }

    const versionPtr: Buffer = ffilib.hams_version();
    if (!ref.isNull(versionPtr)) {
        try {
            console.log(`libhams version: ${ref.readCString(versionPtr, 0)}`);
        } finally {
            ffilib.hams_version_free(versionPtr);
        }
    }

    class Hams {
        private handle: Buffer;
        private started = false;

        constructor(name: string, version: string, address: string, logging: boolean) {
            const ptr: Buffer = ffilib.hams_new(name, version, address, logging);
            if (ref.isNull(ptr)) {
                throw new Error(`hams_new failed: ${readLastError()}`);
            }
            this.handle = ptr;
        }

        insertAlive(boxedProbe: Buffer): void {
            if (ffilib.hams_alive_insert(this.handle, boxedProbe) !== 1) {
                throw new Error(`hams_alive_insert failed: ${readLastError()}`);
            }
        }

        insertReady(boxedProbe: Buffer): void {
            if (ffilib.hams_ready_insert(this.handle, boxedProbe) !== 1) {
                throw new Error(`hams_ready_insert failed: ${readLastError()}`);
            }
        }

        insertStartup(boxedProbe: Buffer): void {
            if (ffilib.hams_startup_insert(this.handle, boxedProbe) !== 1) {
                throw new Error(`hams_startup_insert failed: ${readLastError()}`);
            }
        }

        start(): void {
            if (ffilib.hams_start(this.handle) !== 1) {
                throw new Error(`hams_start failed: ${readLastError()}`);
            }
            this.started = true;
        }

        stop(): void {
            if (this.started) {
                if (ffilib.hams_stop(this.handle) !== 1) {
                    throw new Error(`hams_stop failed: ${readLastError()}`);
                }
                this.started = false;
            }
        }

        free(): void {
            this.stop();
            if (ffilib.hams_free(this.handle) !== 1) {
                throw new Error(`hams_free failed: ${readLastError()}`);
            }
        }
    }

    const hams = new Hams('sample-ts', '0.1.0', '127.0.0.1:18089', true);
    const manual: Buffer = ffilib.probe_manual_new('ts_manual', false);
    const kick: Buffer = ffilib.probe_kick_new('ts_kick', 5000);

    try {
        if (ref.isNull(manual) || ref.isNull(kick)) {
            throw new Error(`probe creation failed: ${readLastError()}`);
        }

        if (ffilib.probe_manual_enable(manual) !== 1) {
            throw new Error(`probe_manual_enable failed: ${readLastError()}`);
        }

        // Each hams_*_insert takes ownership of a freshly boxed probe handle.
        hams.insertAlive(ffilib.probe_manual_boxed(manual));
        hams.insertReady(ffilib.probe_manual_boxed(manual));
        hams.insertStartup(ffilib.probe_manual_boxed(manual));
        hams.insertAlive(ffilib.probe_kick_boxed(kick));

        hams.start();

        const manualState: number = ffilib.probe_manual_check(manual);
        console.log(`manual probe state: ${manualState}`);

        if (ffilib.probe_kick_kick(kick) !== 1) {
            throw new Error(`probe_kick_kick failed: ${readLastError()}`);
        }
    } finally {
        hams.stop();
        if (!ref.isNull(kick)) {
            ffilib.probe_kick_free(kick);
        }
        if (!ref.isNull(manual)) {
            ffilib.probe_manual_free(manual);
        }
        hams.free();
    }

    console.log('DONE');
    process.exit(0);
};
