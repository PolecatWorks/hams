import assert from 'node:assert/strict';
import test from 'node:test';
import {
    Hams,
    KickProbe,
    ManualProbe,
    hamsVersion,
    initLogger,
    type LogRecord,
} from '../src/hams';

test('libhams version, error forwarding, logging, probes, dynamic bind, and graceful drain work end-to-end from TypeScript', async () => {
    const logs: LogRecord[] = [];
    initLogger((record) => {
        logs.push(record);
    });

    const version = hamsVersion();
    assert.match(version, /^hams:\d+\.\d+\.\d+/);

    // Verify FFI last-error forwarding on invalid socket address
    assert.throws(
        () => new Hams('bad-addr', '0.1.0', 'not-a-valid-socket-addr', false),
        /hams_new failed: .+/,
    );

    const hams = new Hams('sample-ts-test', '0.1.0', '127.0.0.1:0', true);
    const manual = new ManualProbe('ts_manual', false);
    const kick = new KickProbe('ts_kick', 5000);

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

        kick.kick();
        await hams.start();

        // Synchronous bind guarantees boundPort is immediately available and listening
        const port = hams.boundPort();
        assert.ok(port !== null && port > 0 && port <= 65535);
        const baseUrl = `http://127.0.0.1:${port}`;

        // /hams/alive -> 200 immediately (no polling/sleep needed)
        const aliveOk = await fetch(`${baseUrl}/hams/alive`);
        assert.equal(aliveOk.status, 200);
        const aliveJson = (await aliveOk.json()) as { valid: boolean };
        assert.equal(aliveJson.valid, true);

        // /hams/ready & /hams/startup -> 200
        const readyOk = await fetch(`${baseUrl}/hams/ready`);
        assert.equal(readyOk.status, 200);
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
