package com.polecatworks.kotlin.samples

import com.sun.jna.Callback
import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.NativeLong
import com.sun.jna.Pointer
import com.sun.jna.Structure

@Structure.FieldOrder("ptr", "len")
open class RustStr : Structure {
    @JvmField var ptr: Pointer? = null
    @JvmField var len: NativeLong = NativeLong(0)

    constructor() : super(ALIGN_GNUC)
    constructor(p: Pointer?) : super(p, ALIGN_GNUC)

    class ByValue : RustStr(), Structure.ByValue

    fun toUtf8String(fallback: String = ""): String {
        val rawPtr = ptr ?: return fallback
        val byteLen = len.toLong()
        if (byteLen <= 0L) {
            return fallback
        }
        return String(rawPtr.getByteArray(0, byteLen.toInt()), Charsets.UTF_8)
    }
}

@Structure.FieldOrder("ptr", "cap", "len")
open class RustString : Structure {
    @JvmField var ptr: Pointer? = null
    @JvmField var cap: NativeLong = NativeLong(0)
    @JvmField var len: NativeLong = NativeLong(0)

    constructor() : super(ALIGN_GNUC)
    constructor(p: Pointer?) : super(p, ALIGN_GNUC)

    class ByValue : RustString(), Structure.ByValue

    fun toUtf8String(fallback: String = ""): String {
        val rawPtr = ptr ?: return fallback
        val byteLen = len.toLong()
        if (byteLen <= 0L) {
            return fallback
        }
        return String(rawPtr.getByteArray(0, byteLen.toInt()), Charsets.UTF_8)
    }
}

@Structure.FieldOrder("level", "target")
open class ExternCMetadata : Structure {
    @JvmField var level: NativeLong = NativeLong(0)
    @JvmField var target: RustStr = RustStr()

    constructor() : super(ALIGN_GNUC)
    constructor(p: Pointer?) : super(p, ALIGN_GNUC)

    class ByValue : ExternCMetadata(), Structure.ByValue
}

@Structure.FieldOrder("metadata", "message", "module_path", "file", "line")
open class ExternCRecord : Structure {
    @JvmField var metadata: ExternCMetadata = ExternCMetadata()
    @JvmField var message: RustString = RustString()
    @JvmField var module_path: RustStr = RustStr()
    @JvmField var file: RustStr = RustStr()
    @JvmField var line: Long = 0L

    constructor() : super(ALIGN_GNUC)
    constructor(p: Pointer?) : super(p, ALIGN_GNUC)
}

fun interface EnabledCallback : Callback {
    fun invoke(metadata: ExternCMetadata.ByValue): Boolean
}

fun interface LogCallback : Callback {
    fun invoke(recordPtr: Pointer?)
}

fun interface FlushCallback : Callback {
    fun invoke()
}

fun interface PrometheusCallback : Callback {
    fun invoke(state: Pointer?): Pointer?
}

fun interface PrometheusFreeCallback : Callback {
    fun invoke(ptr: Pointer?)
}

fun interface CustomCheckCallback : Callback {
    fun invoke(state: Pointer?): Int
}

fun interface CustomFreeCallback : Callback {
    fun invoke(state: Pointer?)
}

@Structure.FieldOrder("enabled", "log", "flush", "level")
open class LogParam : Structure(ALIGN_GNUC) {
    @JvmField var enabled: EnabledCallback? = null
    @JvmField var log: LogCallback? = null
    @JvmField var flush: FlushCallback? = null
    @JvmField var level: NativeLong = NativeLong(ExternCLevelFilter.INFO)

    class ByValue : LogParam(), Structure.ByValue
}

object ExternCLevelFilter {
    const val OFF: Long = 0L
    const val ERROR: Long = 1L
    const val WARN: Long = 2L
    const val INFO: Long = 3L
    const val DEBUG: Long = 4L
    const val TRACE: Long = 5L
}

interface CHams : Library {
    fun hams_version(): Pointer?
    fun hams_version_free(ptr: Pointer?)

    fun hams_last_error_length(): Int
    fun hams_last_error_message(buffer: ByteArray, length: Int): Int
    fun hams_clear_last_error()

    fun hams_logger_init(param: LogParam.ByValue): Int

    fun hams_new(name: String, version: String, address: String): Pointer?
    fun hams_free(ptr: Pointer?): Int
    fun hams_start(ptr: Pointer?): Int
    fun hams_drain(ptr: Pointer?): Int
    fun hams_is_draining(ptr: Pointer?): Int
    fun hams_bound_port(ptr: Pointer?): Int
    fun hams_stop(ptr: Pointer?): Int

    fun hams_register_prometheus(
        ptr: Pointer?,
        myCb: PrometheusCallback,
        myCbFree: PrometheusFreeCallback,
        state: Pointer?,
    ): Int
    fun hams_deregister_prometheus(ptr: Pointer?): Int

    fun hams_alive_insert(ptr: Pointer?, probe: Pointer?): Int
    fun hams_alive_insert_with_options(
        ptr: Pointer?,
        probe: Pointer?,
        timeoutMs: Long,
        cacheTtlMs: Long,
    ): Int
    fun hams_ready_insert(ptr: Pointer?, probe: Pointer?): Int
    fun hams_ready_insert_with_options(
        ptr: Pointer?,
        probe: Pointer?,
        timeoutMs: Long,
        cacheTtlMs: Long,
    ): Int
    fun hams_startup_insert(ptr: Pointer?, probe: Pointer?): Int
    fun hams_startup_insert_with_options(
        ptr: Pointer?,
        probe: Pointer?,
        timeoutMs: Long,
        cacheTtlMs: Long,
    ): Int

    fun probe_manual_new(name: String, check: Boolean): Pointer?
    fun probe_manual_free(ptr: Pointer?): Int
    fun probe_manual_boxed(ptr: Pointer?): Pointer?
    fun probe_manual_enable(ptr: Pointer?): Int
    fun probe_manual_disable(ptr: Pointer?): Int
    fun probe_manual_toggle(ptr: Pointer?): Int
    fun probe_manual_check(ptr: Pointer?): Int

    fun probe_kick_new(name: String, marginMs: Long): Pointer?
    fun probe_kick_free(ptr: Pointer?): Int
    fun probe_kick_boxed(ptr: Pointer?): Pointer?
    fun probe_kick_kick(ptr: Pointer?): Int

    fun probe_custom_new(
        name: String,
        checkCb: CustomCheckCallback?,
        freeStateCb: CustomFreeCallback?,
        state: Pointer?,
    ): Pointer?
    fun probe_custom_free(ptr: Pointer?): Int
    fun probe_custom_boxed(ptr: Pointer?): Pointer?

    fun probe_free(ptr: Pointer?): Int

    companion object {
        @JvmStatic
        fun load(): CHams = Native.load("hams", CHams::class.java)
    }
}

fun CHams.readLastError(): String {
    val len = hams_last_error_length()
    if (len <= 0) {
        return ""
    }
    val buf = ByteArray(len)
    val written = hams_last_error_message(buf, len)
    hams_clear_last_error()
    if (written <= 0) {
        return ""
    }
    val textLen = if (buf[written - 1] == 0.toByte()) written - 1 else written
    return String(buf, 0, textLen, Charsets.UTF_8)
}

fun CHams.readVersion(): String {
    val ptr = hams_version() ?: error("hams_version returned null: ${readLastError()}")
    return try {
        ptr.getString(0)
    } finally {
        hams_version_free(ptr)
    }
}
