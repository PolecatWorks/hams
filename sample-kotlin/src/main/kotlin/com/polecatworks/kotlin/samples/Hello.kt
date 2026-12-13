package com.polecatworks.kotlin.samples

import MyJava
import com.sun.jna.Native

fun main(args: Array<String>) {
    println("Starting Kotlin HaMS sample")

    val myHamsForeign = HamsForeign()
    myHamsForeign.checkMeOut()

    val myJava = MyJava()
    myJava.howdy()

    val hamsLib = Native.load("hams", CHams::class.java)

    val versionPtr = hamsLib.hams_version()
    if (versionPtr != null) {
        try {
            println("JNA libhams version: ${versionPtr.getString(0)}")
        } finally {
            hamsLib.hams_version_free(versionPtr)
        }
    }

    val hams = hamsLib.hams_new("sample-kotlin", "0.1.0", "127.0.0.1:18090", true)
        ?: error("hams_new failed: ${hamsLib.readLastError()}")

    val manual = hamsLib.probe_manual_new("kotlin_manual", false)
    val kick = hamsLib.probe_kick_new("kotlin_kick", 5000L)
    var started = false

    try {
        requireNotNull(manual) { "probe_manual_new failed: ${hamsLib.readLastError()}" }
        requireNotNull(kick) { "probe_kick_new failed: ${hamsLib.readLastError()}" }

        check(hamsLib.probe_manual_enable(manual) == 1) {
            "probe_manual_enable failed: ${hamsLib.readLastError()}"
        }

        // Each hams_*_insert takes ownership of a freshly boxed probe handle.
        check(hamsLib.hams_alive_insert(hams, hamsLib.probe_manual_boxed(manual)) == 1) {
            "hams_alive_insert(manual) failed: ${hamsLib.readLastError()}"
        }
        check(hamsLib.hams_ready_insert(hams, hamsLib.probe_manual_boxed(manual)) == 1) {
            "hams_ready_insert(manual) failed: ${hamsLib.readLastError()}"
        }
        check(hamsLib.hams_startup_insert(hams, hamsLib.probe_manual_boxed(manual)) == 1) {
            "hams_startup_insert(manual) failed: ${hamsLib.readLastError()}"
        }
        check(hamsLib.hams_alive_insert(hams, hamsLib.probe_kick_boxed(kick)) == 1) {
            "hams_alive_insert(kick) failed: ${hamsLib.readLastError()}"
        }

        check(hamsLib.hams_start(hams) == 1) {
            "hams_start failed: ${hamsLib.readLastError()}"
        }
        started = true

        val manualState = hamsLib.probe_manual_check(manual)
        println("Manual probe state: $manualState")

        check(hamsLib.probe_kick_kick(kick) == 1) {
            "probe_kick_kick failed: ${hamsLib.readLastError()}"
        }
    } finally {
        if (started) {
            hamsLib.hams_stop(hams)
        }
        if (kick != null) {
            hamsLib.probe_kick_free(kick)
        }
        if (manual != null) {
            hamsLib.probe_manual_free(manual)
        }
        hamsLib.hams_free(hams)
    }

    println("DONE")
}
