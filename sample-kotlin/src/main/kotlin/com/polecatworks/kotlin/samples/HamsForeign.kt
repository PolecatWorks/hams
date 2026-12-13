package com.polecatworks.kotlin.samples

import com.polecatworks.hams.ExternCRecord
import com.polecatworks.hams.LogParam
import com.polecatworks.hams.RustStr
import com.polecatworks.hams.RustString
import com.polecatworks.hams.hams_h
import java.lang.foreign.MemoryAddress
import java.lang.foreign.MemorySegment
import java.lang.foreign.MemorySession
import java.lang.foreign.ValueLayout
import java.nio.charset.StandardCharsets

// https://blog.arkey.fr/2021/09/04/a-practical-look-at-jep-412-in-jdk17-with-libsodium/
// https://docs.oracle.com/en/java/javase/19/docs/api/java.base/java/lang/foreign/package-summary.html

private fun readUtf8Slice(
    ptr: MemoryAddress,
    len: Long,
    session: MemorySession,
    fallback: String = "",
): String {
    if (ptr == MemoryAddress.NULL || len <= 0L) {
        return fallback
    }
    val bytes = MemorySegment.ofAddress(ptr, len, session).toArray(ValueLayout.JAVA_BYTE)
    return String(bytes, StandardCharsets.UTF_8)
}

class HamsForeign {
    init {
        println("Initializing HamsForeign logger bridge")
        System.loadLibrary("hams")
        val session = MemorySession.openImplicit()

        val myLogParamMS = LogParam.allocate(session)

        val myEnabledMS = LogParam.enabled.allocate({ _: MemorySegment ->
            true
        }, session)
        LogParam.`enabled$set`(myLogParamMS, myEnabledMS.address())

        val myLogMS = LogParam.log.allocate({ recordAddr: MemoryAddress ->
            if (recordAddr == MemoryAddress.NULL) {
                return@allocate
            }
            val recordMS = ExternCRecord.ofAddress(recordAddr, session)
            val messageMS = ExternCRecord.`message$slice`(recordMS)
            val modulePathMS = ExternCRecord.`module_path$slice`(recordMS)

            val modulePath = readUtf8Slice(
                RustStr.`ptr$get`(modulePathMS),
                RustStr.`len$get`(modulePathMS),
                session,
                "<unknown>",
            )
            val message = readUtf8Slice(
                RustString.`ptr$get`(messageMS),
                RustString.`len$get`(messageMS),
                session,
            )

            println("Kotlin Log($modulePath): $message")
        }, session)
        LogParam.`log$set`(myLogParamMS, myLogMS.address())

        val myFlushMS = LogParam.flush.allocate({
            System.out.flush()
        }, session)
        LogParam.`flush$set`(myLogParamMS, myFlushMS.address())

        LogParam.`level$set`(myLogParamMS, hams_h.ExternCLevelFilter_Info().toLong())

        hams_h.hams_logger_init(myLogParamMS)
    }

    fun checkMeOut() {
        println("HamsForeign logging bridge initialized")
    }
}
