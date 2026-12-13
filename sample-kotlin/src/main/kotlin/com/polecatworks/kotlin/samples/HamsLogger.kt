package com.polecatworks.kotlin.samples

import com.sun.jna.NativeLong
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

data class HamsLogEntry(
    val level: Long,
    val modulePath: String,
    val message: String,
)

/**
 * Thread-safe JNA bridge for ffi-log2 callbacks.
 * Callback references are retained for process lifetime because libhams installs a single global logger.
 */
object HamsLogger {
    private val initialized = AtomicBoolean(false)
    private val sink = AtomicReference<(HamsLogEntry) -> Unit> { entry ->
        println("Kotlin Log(${entry.modulePath}): ${entry.message}")
    }

    // Keep strong references to JNA callback proxies so GC never collects them while libhams is loaded.
    private val enabledCb = EnabledCallback { _ -> true }
    private val logCb = LogCallback { recordPtr ->
        if (recordPtr == null) {
            return@LogCallback
        }
        val record = ExternCRecord(recordPtr).apply { read() }
        val entry = HamsLogEntry(
            level = record.metadata.level.toLong(),
            modulePath = record.module_path.toUtf8String("<unknown>"),
            message = record.message.toUtf8String(""),
        )
        sink.get().invoke(entry)
    }
    private val flushCb = FlushCallback {
        System.out.flush()
    }

    fun init(
        hamsLib: CHams,
        level: Long = ExternCLevelFilter.INFO,
        onLog: ((HamsLogEntry) -> Unit)? = null,
    ) {
        if (onLog != null) {
            sink.set(onLog)
        }
        if (initialized.compareAndSet(false, true)) {
            val param = LogParam.ByValue().apply {
                enabled = enabledCb
                log = logCb
                flush = flushCb
                this.level = NativeLong(level)
            }
            check(hamsLib.hams_logger_init(param) == 1) {
                "hams_logger_init failed: ${hamsLib.readLastError()}"
            }
        }
    }
}
