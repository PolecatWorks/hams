package com.polecatworks.kotlin.samples

import MyJava
import com.sun.jna.Native
import com.sun.jna.Pointer
import org.junit.Test
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class HelloTest {
    private fun httpGet(client: HttpClient, url: String): HttpResponse<String> {
        val request = HttpRequest.newBuilder()
            .uri(URI.create(url))
            .timeout(Duration.ofSeconds(2))
            .GET()
            .build()
        return client.send(request, HttpResponse.BodyHandlers.ofString())
    }

    @Test
    fun endToEndLibraryLifecycleProbesLoggingPrometheusAndDrain() {
        val hamsLib = CHams.load()
        val capturedLogs = CopyOnWriteArrayList<HamsLogEntry>()
        HamsLogger.init(hamsLib) { entry -> capturedLogs.add(entry) }

        // 1. Version query from both Kotlin and Java
        val kotlinVersion = hamsLib.readVersion()
        val javaVersion = MyJava().readVersion(hamsLib)
        assertTrue(kotlinVersion.startsWith("hams:"), "unexpected version: $kotlinVersion")
        assertEquals(kotlinVersion, javaVersion)

        // 2. FFI last-error forwarding on invalid address
        val invalidHams = hamsLib.hams_new("bad-addr", "0.1.0", "not-a-valid-address")
        assertNull(invalidHams)
        val lastErr = hamsLib.readLastError()
        assertTrue(lastErr.isNotBlank(), "expected non-empty FFI last error after invalid hams_new")

        // 3. Full lifecycle + ephemeral :0 bind + probes + custom probe + Prometheus + graceful drain
        val hams = hamsLib.hams_new("sample-kotlin-test", "0.1.0", "127.0.0.1:0")
        assertNotNull(hams, "hams_new failed: ${hamsLib.readLastError()}")
        assertEquals(0, hamsLib.hams_bound_port(hams))
        assertEquals(0, hamsLib.hams_is_draining(hams))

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

        // Keep JNA callback references pinned strongly until after hams_free completes.
        val customHealthy = AtomicBoolean(true)
        val customFreeCount = AtomicInteger(0)
        val customStatePeer = Native.malloc(4L)
        val customCheckCb = CustomCheckCallback { _ -> if (customHealthy.get()) 1 else 0 }
        val customFreeCb = CustomFreeCallback { ptr ->
            if (ptr != null) {
                Native.free(Pointer.nativeValue(ptr))
                customFreeCount.incrementAndGet()
            }
        }

        val manual = hamsLib.probe_manual_new("kotlin_manual", false)
        val kick = hamsLib.probe_kick_new("kotlin_kick", 5_000L)
        var custom: Pointer? = null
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
            assertEquals(
                1,
                hamsLib.hams_ready_insert_with_options(
                    hams,
                    hamsLib.probe_manual_boxed(manual),
                    2_000L,
                    0L,
                ),
            )
            assertEquals(1, hamsLib.hams_startup_insert(hams, hamsLib.probe_manual_boxed(manual)))
            assertEquals(1, hamsLib.hams_alive_insert(hams, hamsLib.probe_kick_boxed(kick)))
            assertEquals(1, hamsLib.probe_kick_kick(kick))

            custom = hamsLib.probe_custom_new("kotlin_custom", customCheckCb, customFreeCb, Pointer(customStatePeer))
            assertNotNull(custom, "probe_custom_new failed: ${hamsLib.readLastError()}")
            assertEquals(1, hamsLib.hams_alive_insert(hams, hamsLib.probe_custom_boxed(custom)))
            // Free concrete handle early; HaMS retains shared Arc so destructor must wait for hams_free.
            assertEquals(1, hamsLib.probe_custom_free(custom))
            custom = null
            assertEquals(0, customFreeCount.get())

            assertEquals(1, hamsLib.hams_start(hams))
            started = true

            // Synchronous bind guarantees bound_port is immediately populated and listening
            val port = hamsLib.hams_bound_port(hams)
            assertTrue(port in 1..65535, "expected valid bound port, got $port")
            val baseUrl = "http://127.0.0.1:$port"

            val http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(2)).build()

            // /hams/alive, /hams/alive_verbose, /hams/ready, /hams/startup -> 200 immediately (no retry loop needed)
            assertEquals(200, httpGet(http, "$baseUrl/hams/alive").statusCode())
            val aliveVerbose = httpGet(http, "$baseUrl/hams/alive_verbose")
            assertEquals(200, aliveVerbose.statusCode())
            assertTrue(
                aliveVerbose.body().contains("\"duration_ms\":") &&
                    aliveVerbose.body().contains("kotlin_custom"),
                "expected duration_ms and kotlin_custom in alive_verbose: ${aliveVerbose.body()}",
            )
            assertEquals(200, httpGet(http, "$baseUrl/hams/ready").statusCode())
            assertEquals(200, httpGet(http, "$baseUrl/hams/startup").statusCode())

            // /hams/metrics merges built-in HaMS Prometheus series with JVM Prometheus callback
            val metricsResp = httpGet(http, "$baseUrl/hams/metrics")
            assertEquals(200, metricsResp.statusCode())
            assertTrue(
                metricsResp.body().contains("hams_draining 0"),
                "expected hams_draining 0 in metrics, got: ${metricsResp.body()}",
            )
            assertTrue(
                metricsResp.body().contains("hams_probe_status{probe=\"kotlin_custom\",tier=\"alive\"} 1"),
                "expected hams_probe_status for kotlin_custom, got: ${metricsResp.body()}",
            )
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
            assertEquals(503, httpGet(http, "$baseUrl/hams/alive").statusCode())

            // Toggling back on restores 200
            assertEquals(1, hamsLib.probe_manual_toggle(manual))
            assertEquals(1, hamsLib.probe_manual_check(manual))
            assertEquals(1, hamsLib.probe_kick_kick(kick))
            assertEquals(200, httpGet(http, "$baseUrl/hams/alive").statusCode())

            // Custom Kotlin callback probe toggles /hams/alive 200 -> 503 -> 200
            customHealthy.set(false)
            assertEquals(503, httpGet(http, "$baseUrl/hams/alive").statusCode())
            customHealthy.set(true)
            assertEquals(200, httpGet(http, "$baseUrl/hams/alive").statusCode())

            // Kubernetes preStop (/hams/shutdown) enters Draining: /hams/ready -> 503, /hams/alive -> 200
            assertEquals(200, httpGet(http, "$baseUrl/hams/shutdown").statusCode())
            assertEquals(1, hamsLib.hams_is_draining(hams))
            assertEquals(503, httpGet(http, "$baseUrl/hams/ready").statusCode())
            assertEquals(200, httpGet(http, "$baseUrl/hams/alive").statusCode())
        } finally {
            if (started) {
                assertEquals(1, hamsLib.hams_stop(hams))
                assertEquals(0, hamsLib.hams_bound_port(hams))
                assertEquals(0, hamsLib.hams_is_draining(hams))
            }
            if (prometheusRegistered) {
                assertEquals(1, hamsLib.hams_deregister_prometheus(hams))
            }
            if (custom != null) {
                assertEquals(1, hamsLib.probe_custom_free(custom))
            }
            if (kick != null) {
                assertEquals(1, hamsLib.probe_kick_free(kick))
            }
            if (manual != null) {
                assertEquals(1, hamsLib.probe_manual_free(manual))
            }
            assertEquals(1, hamsLib.hams_free(hams))
        }

        // Single invocation of custom state destructor occurred once hams_free dropped final Arc
        assertEquals(1, customFreeCount.get())
        // Keep JNA callback objects reachable across the assertion
        assertTrue(customCheckCb.toString().isNotEmpty() && customFreeCb.toString().isNotEmpty())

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
