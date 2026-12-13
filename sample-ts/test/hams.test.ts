import assert from 'node:assert/strict';
import test from 'node:test';
import {
    CustomProbe,
    Hams,
    KickProbe,
    ManualProbe,
    hamsVersion,
    initLogger,
    type LogRecord,
} from '../src/hams';

test('libhams version, error forwarding, logging, probes, custom probe, dynamic bind, and graceful drain work end-to-end from TypeScript', async () => {
    const logs: LogRecord[] = [];
    initLogger((record) => {
        logs.push(record);
    });

    const version = hamsVersion();
    assert.match(version, /^hams:\d+\.\d+\.\d+/);

    // Verify FFI last-error forwarding on invalid socket address
    assert.throws(
        () => new Hams('bad-addr', '0.1.0', 'not-a-valid-socket-addr'),
        /hams_new failed: .+/,
    );

    const hams = new Hams('sample-ts-test', '0.1.0', '127.0.0.1:0');
    const manual = new ManualProbe('ts_manual', false);
    const kick = new KickProbe('ts_kick', 5000);
    let customHealthy = true;
    const custom = new CustomProbe('ts_custom', () => customHealthy);
    let readyCalls = 0;
    const cachedCustom = new CustomProbe('ts_cached', () => {
        readyCalls += 1;
        return true;
    });

    try {
        assert.equal(hams.boundPort(), null);
        assert.equal(hams.isDraining(), false);

        assert.equal(manual.check(), false);
        manual.enable();
        assert.equal(manual.check(), true);

        hams.insertAlive(manual.boxed());
        hams.insertReady(manual.boxed());
        hams.insertStartup(manual.boxed());
        hams.insertAlive(kick.boxed());
        hams.insertAlive(custom.boxed());
        hams.insertReadyWithOptions(cachedCustom.boxed(), 2000, 500);

        // Free handles early while registered in HaMS; JS callbacks remain pinned until after hams.free()
        custom.freeHandle();
        cachedCustom.freeHandle();

        kick.kick();
        await hams.start();

        // Synchronous bind guarantees boundPort is immediately available and listening
        const port = hams.boundPort();
        assert.ok(port !== null && port > 0 && port <= 65535);
        const baseUrl = `http://127.0.0.1:${port}`;

        // /hams/alive & /hams/alive_verbose -> 200 immediately and include custom probe latency
        const aliveOk = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(aliveOk.status, 200);
        const aliveJson = (await aliveOk.json()) as { valid: boolean };
        assert.equal(aliveJson.valid, true);

        const aliveVerbose = await fetch(`${baseUrl}/hams/alive_verbose`);
        assert.equal(aliveVerbose.status, 200);
        const verboseJson = (await aliveVerbose.json()) as {
            valid: boolean;
            details: Array<{ name: string; valid: boolean; duration_ms: number }>;
        };
        assert.ok(
            verboseJson.details.some(
                (d) =>
                    d.name === 'ts_custom' &&
                    d.valid === true &&
                    typeof d.duration_ms === 'number' &&
                    d.duration_ms >= 0,
            ),
            `expected ts_custom with numeric duration_ms in verbose details: ${JSON.stringify(verboseJson)}`,
        );

        // /hams/ready_verbose -> first call populates TTL cache (cached: false), second hits (cached: true)
        const readyV1 = await fetch(`${baseUrl}/hams/ready_verbose`);
        assert.equal(readyV1.status, 200);
        const readyJson1 = (await readyV1.json()) as {
            valid: boolean;
            details: Array<{ name: string; valid: boolean; cached?: boolean }>;
        };
        const cachedEntry1 = readyJson1.details.find((d) => d.name === 'ts_cached');
        assert.ok(
            cachedEntry1 && cachedEntry1.cached === false,
            `expected initial ts_cached miss (cached: false): ${JSON.stringify(readyJson1)}`,
        );

        const readyV2 = await fetch(`${baseUrl}/hams/ready_verbose`);
        assert.equal(readyV2.status, 200);
        const readyJson2 = (await readyV2.json()) as {
            valid: boolean;
            details: Array<{ name: string; valid: boolean; cached?: boolean }>;
        };
        const cachedEntry2 = readyJson2.details.find((d) => d.name === 'ts_cached');
        assert.ok(
            cachedEntry2 && cachedEntry2.cached === true,
            `expected subsequent ts_cached hit (cached: true): ${JSON.stringify(readyJson2)}`,
        );

        const readyOk = await fetch(`${baseUrl}/hams/ready`);
        assert.equal(readyOk.status, 200);
        assert.equal(readyCalls, 1);

        // /hams/metrics exposes valid built-in Prometheus series
        const metricsResp = await fetch(`${baseUrl}/hams/metrics`);
        assert.equal(metricsResp.status, 200);
        const metricsBody = await metricsResp.text();
        assert.ok(metricsBody.includes('hams_draining 0'), metricsBody);
        assert.ok(
            metricsBody.includes('hams_probe_status{tier="alive",probe="ts_custom"} 1'),
            metricsBody,
        );
        assert.ok(
            metricsBody.includes('hams_probe_cache_hits_total{tier="ready",probe="ts_cached"} 2'),
            metricsBody,
        );

        const startupOk = await fetch(`${baseUrl}/hams/startup`);
        assert.equal(startupOk.status, 200);

        // Disable manual probe -> /hams/alive flips to 503
        manual.disable();
        assert.equal(manual.check(), false);
        const aliveFail = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(aliveFail.status, 503);

        // Toggle manual probe back on -> /hams/alive returns to 200
        manual.toggle();
        assert.equal(manual.check(), true);
        kick.kick();
        const aliveRecovered = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(aliveRecovered.status, 200);

        // Toggle TypeScript CustomProbe callback -> 503 -> 200
        customHealthy = false;
        const customFail = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(customFail.status, 503);

        customHealthy = true;
        const customRecovered = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(customRecovered.status, 200);

        // Kubernetes preStop (/hams/shutdown) enters Draining: /hams/ready -> 503, /hams/alive -> 200
        const shutdownResp = await fetch(`${baseUrl}/hams/shutdown`);
        assert.equal(shutdownResp.status, 200);
        assert.equal(hams.isDraining(), true);

        const readyDraining = await fetch(`${baseUrl}/hams/ready`);
        assert.equal(readyDraining.status, 503);
        const aliveDraining = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(aliveDraining.status, 200);
    } finally {
        await hams.stop();
        assert.equal(hams.boundPort(), null);
        assert.equal(hams.isDraining(), false);
        kick.free();
        manual.free();
        await hams.free();
        custom.free();
        cachedCustom.free();
    }

    // Verify ffi-log2 forwarded logs from both main thread and background Tokio thread
    assert.ok(
        logs.some((r) => r.message.includes('Registering HaMS: sample-ts-test')),
        'expected main-thread registration log from libhams',
    );
    assert.ok(
        logs.some((r) => r.message.includes('Serving HaMS (sample-ts-test)')),
        'expected background Tokio thread log from libhams',
    );
});
