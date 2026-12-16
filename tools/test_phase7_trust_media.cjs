// Exercise the real inline fixture with fake media devices and a manual clock.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const vm = require("node:vm");

const source = readFileSync(0, "utf8");

function fixture() {
    let now = 0;
    let nextTimer = 0;
    const timers = new Map();
    const requests = [];
    const document = new EventTarget();
    const window = new EventTarget();
    document.visibilityState = "visible";
    const context = vm.createContext({
        document, window, isSecureContext: true,
        performance: { now: () => now },
        navigator: {
            permissions: { query: async () => ({ state: "prompt" }) },
            mediaDevices: {
                getSupportedConstraints: () => ({ deviceId: true }),
                getUserMedia(constraints) {
                    requests.push({ constraints });
                    return new Promise((resolve, reject) => {
                        Object.assign(requests.at(-1), { resolve, reject });
                    });
                },
            },
        },
        setTimeout(callback, delay) {
            const id = ++nextTimer;
            timers.set(id, { callback, deadline: now + delay });
            return id;
        },
        clearTimeout: id => timers.delete(id),
    });
    vm.runInContext(source, context);

    return {
        probe: context.observeMissingDevice,
        receipt: context.trustHeaders,
        requests,
        window,
        document,
        tick(ms, deliverTimers = true) {
            now += ms;
            if (!deliverTimers) return;
            for (const [id, timer] of timers) {
                if (timer.deadline <= now) {
                    timers.delete(id);
                    timer.callback();
                }
            }
        },
        visibility(state) {
            document.visibilityState = state;
            document.dispatchEvent(new Event("visibilitychange"));
        },
    };
}

const flush = () => new Promise(resolve => setImmediate(resolve));

async function run() {
    const late = fixture();
    const audit = late.receipt();
    await flush();
    assert.equal(JSON.stringify(late.requests[0].constraints),
        '{"video":{"deviceId":{"exact":"MISSING_DEVICE"}}}');
    late.tick(1000);
    late.visibility("hidden");
    late.visibility("visible");
    late.tick(1999);
    assert.equal(late.requests.length, 1);
    late.tick(1);
    await flush();
    assert.equal(JSON.stringify(late.requests[1].constraints),
        '{"audio":{"deviceId":{"exact":"MISSING_DEVICE"}}}');
    late.requests[0].reject({ name: "NotFoundError" });
    late.requests[1].reject({ name: "NotAllowedError" });
    const { "X-Rustriva-Trust": header } = await audit;
    assert.match(header, /,timeout:hidden:no-event:late-no-match,denied:visible:no-event:in-time,/);
    assert.equal(late.requests.length, 2);

    const suspended = fixture();
    const sample = suspended.probe("video");
    suspended.document.dispatchEvent(new Event("freeze"));
    // Let the clock pass the deadline before the scheduled timer gets a turn.
    suspended.tick(3001, false);
    suspended.requests[0].reject({ name: "OverconstrainedError" });
    assert.equal((await sample)(), "timeout:visible:freeze:late-no-match");

    const pending = fixture();
    const pendingProbe = pending.probe("audio");
    pending.window.dispatchEvent(new Event("pagehide"));
    pending.tick(3000);
    const snapshot = await pendingProbe;
    assert.equal(snapshot(), "timeout:visible:pagehide:pending");
    pending.visibility("hidden");
    let stopped = 0;
    pending.requests[0].resolve({ getTracks: () => [{ stop: () => ++stopped }] });
    await flush();
    assert.equal(stopped, 1);
    assert.equal(snapshot(), "timeout:visible:pagehide:late-stream");

    const inactive = fixture();
    const inactiveProbe = inactive.probe("video");
    inactive.requests[0].reject({ name: "InvalidStateError" });
    assert.equal((await inactiveProbe)(), "inactive:visible:no-event:in-time");
}

run().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
