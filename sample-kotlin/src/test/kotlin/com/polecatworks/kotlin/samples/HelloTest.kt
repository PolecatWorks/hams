package com.polecatworks.kotlin.samples

import MyJava
import com.sun.jna.Native
import com.sun.jna.Pointer
import org.junit.Test
import java.net.ServerSocket
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class HelloTest {
    private fun allocateFreePort(): Int =
        ServerSocket(0).use { it.localPort }

    private fun waitForHttpGet(
        client: HttpClient,
        url: String,
        timeoutMs: Long = 5_000L,
    ): HttpResponse<String> {
        val deadline = System.currentTimeMillis() + timeoutMs
        var lastError: Throwable? = null
        val request = HttpRequest.newBuilder()
            .uri(URI.create(url))
            .timeout(Duration.ofSeconds(2))
            .GET()
            .build()
        while (System.currentTimeMillis() < deadline) {
            try {
                return client.send(request, HttpResponse.BodyHandlers.ofString())
            } catch (ex: Exception) {
                lastError = ex
                Thread.sleep(50)
            }
        }
        throw AssertionError("Timed out waiting for $url", lastError)
    }

    @Test
    fun endToEndLibraryLifecycleProbesLoggingAndPrometheus() {
        val hamsLib = CHams.load()
        val capturedLogs = CopyOnWriteArrayList<HamsLogEntry>()
        HamsLogger.init(hamsLib) { entry -> capturedLogs.add(entry) }

        // 1. Version query from both Kotlin and Java
        val kotlinVersion = hamsLib.readVersion()
        val javaVersion = MyJava().readVersion(hamsLib)
        assertTrue(kotlinVersion.startsWith("hams:"), "unexpected version: $kotlinVersion")
        assertEquals(kotlinVersion, javaVersion)

        // 2. FFI last-error forwarding on invalid address
        val invalidHams = hamsLib.hams_new("bad-addr", "0.1.0", "not-a-valid-address", false)
        assertNull(invalidHams)
        val lastErr = hamsLib.readLastError()
        assertTrue(lastErr.isNotBlank(), "expected non-empty FFI last error after invalid hams_new")

        // 3. Full lifecycle + probes + Prometheus callback + live HTTP checks
        val port = allocateFreePort()
        val baseUrl = "http://127.0.0.1:$port"
        val hams = hamsLib.hams_new("sample-kotlin-test", "0.1.0", "127.0.0.1:$port", true)
        assertNotNull(hams, "hams_new failed: ${hamsLib.readLastError()}")

        val prometheusFreeCount = AtomicInteger(0)
        val prometheusCb = PrometheusCallback { _ ->
            val payload = "# TYPE sample_kotlin_up gauge\nsample_kotlin_up 1\n".toByteArray(Charsets.UTF_8)
            val peer = Native.malloc((payload.size + 1).toLong())
            val ptr = Pointer(peer)
            ptr.write(0, payload, 0, payload.size)
            ptr.setByte(payload.size.toLong(), 0)
            ptr
        }
        val prometheusFreeCb = PrometheusFreeCallback { ptr ->
            if (ptr != null) {
                Native.free(Pointer.nativeValue(ptr))
                prometheusFreeCount.incrementAndGet()
            }
        }

        val manual = hamsLib.probe_manual_new("kotlin_manual", false)
        val kick = hamsLib.probe_kick_new("kotlin_kick", 5_000L)
        var started = false
        var prometheusRegistered = false

        try {
            assertNotNull(manual)
            assertNotNull(kick)

            assertEquals(1, hamsLib.hams_register_prometheus(hams, prometheusCb, prometheusFreeCb, null))
            prometheusRegistered = true

            assertEquals(0, hamsLib.probe_manual_check(manual))
            assertEquals(1, hamsLib.probe_manual_enable(manual))
            assertEquals(1, hamsLib.probe_manual_check(manual))

            assertEquals(1, hamsLib.hams_alive_insert(hams, hamsLib.probe_manual_boxed(manual)))
            assertEquals(1, hamsLib.hams_ready_insert(hams, hamsLib.probe_manual_boxed(manual)))
            assertEquals(1, hamsLib.hams_startup_insert(hams, hamsLib.probe_manual_boxed(manual)))
            assertEquals(1, hamsLib.hams_alive_insert(hams, hamsLib.probe_kick_boxed(kick)))
            assertEquals(1, hamsLib.probe_kick_kick(kick))

            assertEquals(1, hamsLib.hams_start(hams))
            started = true

            val http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(2)).build()

            // /hams/alive, /hams/ready, /hams/startup -> 200
            val aliveOk = waitForHttpGet(http, "$baseUrl/hams/alive")
            assertEquals(200, aliveOk.statusCode())

            val readyOk = waitForHttpGet(http, "$baseUrl/hams/ready")
            assertEquals(200, readyOk.statusCode())

            val startupOk = waitForHttpGet(http, "$baseUrl/hams/startup")
            assertEquals(200, startupOk.statusCode())

            // /hams/metrics invokes JVM Prometheus callback and frees native allocation
            val metricsResp = waitForHttpGet(http, "$baseUrl/hams/metrics")
            assertEquals(200, metricsResp.statusCode())
            assertTrue(
                metricsResp.body().contains("sample_kotlin_up 1"),
                "expected custom metric in body, got: ${metricsResp.body()}",
            )
            assertTrue(
                prometheusFreeCount.get() >= 1,
                "expected PrometheusFreeCallback to be called",
            )

            // Disabling manual probe flips /hams/alive to 503
            assertEquals(1, hamsLib.probe_manual_disable(manual))
            assertEquals(0, hamsLib.probe_manual_check(manual))
            val aliveFail = waitForHttpGet(http, "$baseUrl/hams/alive")
            assertEquals(503, aliveFail.statusCode())

            // Toggling back on restores 200
            assertEquals(1, hamsLib.probe_manual_toggle(manual))
            assertEquals(1, hamsLib.probe_manual_check(manual))
            assertEquals(1, hamsLib.probe_kick_kick(kick))
            val aliveRecovered = waitForHttpGet(http, "$baseUrl/hams/alive")
            assertEquals(200, aliveRecovered.statusCode())
        } finally {
            if (started) {
                assertEquals(1, hamsLib.hams_stop(hams))
            }
            if (prometheusRegistered) {
                assertEquals(1, hamsLib.hams_deregister_prometheus(hams))
            }
            if (kick != null) {
                assertEquals(1, hamsLib.probe_kick_free(kick))
            }
            if (manual != null) {
                assertEquals(1, hamsLib.probe_manual_free(manual))
            }
            assertEquals(1, hamsLib.hams_free(hams))
        }

        // Verify ffi-log2 forwarded logs from both JVM main thread and Rust Tokio background thread
        assertTrue(
            capturedLogs.any { it.message.contains("Registering HaMS: sample-kotlin-test") },
            "expected main-thread log entry in $capturedLogs",
        )
        assertTrue(
            capturedLogs.any { it.message.contains("Serving HaMS (sample-kotlin-test)") },
            "expected background Tokio thread log entry in $capturedLogs",
        )
    }
}
