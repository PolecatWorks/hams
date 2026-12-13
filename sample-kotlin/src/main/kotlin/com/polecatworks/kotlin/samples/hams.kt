package com.polecatworks.kotlin.samples

import com.sun.jna.*

// https://www.baeldung.com/java-jna-dynamic-libraries
// https://java-native-access.github.io/jna/5.12.1/javadoc/index.html

class RustStr(
    @JvmField var ptr: Pointer? = null,
    @JvmField var len: NativeLong = NativeLong(0),
) : Structure(Structure.ALIGN_GNUC) {
    override fun getFieldOrder() = listOf("ptr", "len")
}

class RustString(
    @JvmField var ptr: Pointer? = null,
    @JvmField var cap: NativeLong = NativeLong(0),
    @JvmField var len: NativeLong = NativeLong(0),
) : Structure(Structure.ALIGN_GNUC) {
    override fun getFieldOrder() = listOf("ptr", "cap", "len")
}

class ExternCMetadata(
    @JvmField var level: NativeLong = NativeLong(0),
    @JvmField var target: RustStr = RustStr(),
) : Structure(Structure.ALIGN_GNUC) {
    override fun getFieldOrder() = listOf("level", "target")
}

class ExternCRecord(
    @JvmField var metadata: ExternCMetadata = ExternCMetadata(),
    @JvmField var message: RustString = RustString(),
    @JvmField var module_path: RustStr = RustStr(),
    @JvmField var file: RustStr = RustStr(),
    @JvmField var line: Long = 0L,
) : Structure(Structure.ALIGN_GNUC) {
    override fun getFieldOrder() = listOf("metadata", "message", "module_path", "file", "line")
}

interface CHams : Library {
    fun hams_version(): Pointer?
    fun hams_version_free(ptr: Pointer?)

    fun hams_last_error_length(): Int
    fun hams_last_error_message(buffer: ByteArray, length: Int): Int
    fun hams_clear_last_error()

    fun hams_new(name: String, version: String, address: String, logging: Boolean): Pointer?
    fun hams_free(ptr: Pointer?): Int
    fun hams_start(ptr: Pointer?): Int
    fun hams_stop(ptr: Pointer?): Int

    fun hams_alive_insert(ptr: Pointer?, probe: Pointer?): Int
    fun hams_ready_insert(ptr: Pointer?, probe: Pointer?): Int
    fun hams_startup_insert(ptr: Pointer?, probe: Pointer?): Int

    fun probe_manual_new(name: String, check: Boolean): Pointer?
    fun probe_manual_free(ptr: Pointer?): Int
    fun probe_manual_boxed(ptr: Pointer?): Pointer?
    fun probe_manual_enable(ptr: Pointer?): Int
    fun probe_manual_disable(ptr: Pointer?): Int
    fun probe_manual_check(ptr: Pointer?): Int

    fun probe_kick_new(name: String, marginMs: Long): Pointer?
    fun probe_kick_free(ptr: Pointer?): Int
    fun probe_kick_boxed(ptr: Pointer?): Pointer?
    fun probe_kick_kick(ptr: Pointer?): Int

    fun probe_free(ptr: Pointer?): Int
}

fun CHams.readLastError(): String {
    val len = hams_last_error_length()
    if (len <= 0) {
        return "no last error recorded"
    }
    val buf = ByteArray(len)
    val written = hams_last_error_message(buf, len)
    hams_clear_last_error()
    if (written <= 0) {
        return "failed to read last error ($written)"
    }
    val textLen = if (buf[written - 1] == 0.toByte()) written - 1 else written
    return String(buf, 0, textLen, Charsets.UTF_8)
}
