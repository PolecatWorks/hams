import assert from 'node:assert/strict';
import net from 'node:net';
import test from 'node:test';
import {
    Hams,
    KickProbe,
    ManualProbe,
    hamsVersion,
    initLogger,
    type LogRecord,
} from '../src/hams';

function getFreePort(): Promise<number> {
    return new Promise((resolve, reject) => {
        const srv = net.createServer();
        srv.unref();
        srv.on('error', reject);
        srv.listen(0, '127.0.0.1', () => {
            const addr = srv.address();
            if (!addr || typeof addr === 'string') {
                srv.close(() => reject(new Error('failed to allocate ephemeral port')));
                return;
            }
            const port = addr.port;
            srv.close((err) => (err ? reject(err) : resolve(port)));
        });
    });
}

async function waitForServer(url: string, timeoutMs = 5000): Promise<Response> {
    const deadline = Date.now() + timeoutMs;
    let lastError: unknown;
    while (Date.now() < deadline) {
        try {
            return await fetch(url);
        } catch (err) {
            lastError = err;
            await new Promise((r) => setTimeout(r, 50));
        }
    }
    throw new Error(`Timed out waiting for ${url}: ${String(lastError)}`);
}

test('libhams version, error forwarding, logging, probes, and HTTP endpoints work end-to-end from TypeScript', async () => {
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

    const port = await getFreePort();
    const baseUrl = `http://127.0.0.1:${port}`;
    const hams = new Hams('sample-ts-test', '0.1.0', `127.0.0.1:${port}`, true);
    const manual = new ManualProbe('ts_manual', false);
    const kick = new KickProbe('ts_kick', 5000);

    try {
        assert.equal(manual.check(), false);
        manual.enable();
        assert.equal(manual.check(), true);

        hams.insertAlive(manual.boxed());
        hams.insertReady(manual.boxed());
        hams.insertStartup(manual.boxed());
        hams.insertAlive(kick.boxed());

        kick.kick();
        hams.start();

        // /hams/alive -> 200 when manual enabled & kick fresh
        const aliveOk = await waitForServer(`${baseUrl}/hams/alive`);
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
    } finally {
        await hams.stop();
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
