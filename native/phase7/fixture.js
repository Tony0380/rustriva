"use strict";

const cacheName = "rustriva-phase7";

function expect(condition) {
    if (!condition) throw new Error("Fixture assertion failed");
}

async function check(operation) {
    let timer;
    try {
        return await Promise.race([
            Promise.resolve().then(operation),
            new Promise(resolve => { timer = setTimeout(() => resolve("timeout"), 7000); }),
        ]);
    } catch {
        return "failed";
    } finally {
        clearTimeout(timer);
    }
}

async function manifest() {
    const response = await fetch("app.webmanifest");
    const data = await response.json();
    expect(response.ok && response.headers.get("content-type") === "application/manifest+json");
    expect(data.display === "standalone" && new URL(data.scope, location.href).origin === location.origin);
    expect(new URL(data.start_url, location.href).href === location.href);
    return "passed";
}

async function worker() {
    if (!navigator.serviceWorker || !globalThis.caches) return "unavailable";
    const workers = navigator.serviceWorker;
    const registration = await workers.register("worker.js");
    if (!workers.controller) {
        await new Promise(resolve => workers.addEventListener("controllerchange", resolve, {once: true}));
    }
    expect(workers.controller?.scriptURL === new URL("worker.js", location.href).href);
    try {
        const outage = await fetch("simulate-origin-failure", {cache: "no-store"});
        const uncached = await fetch("cached.txt?network", {cache: "no-store"});
        const cached = await fetch("cached.txt", {cache: "no-store"});
        expect(outage.status === 204 && uncached.status === 503 && cached.ok);
        expect(await cached.text() === "Rustriva offline fixture\n");
    } finally {
        const removed = await registration.unregister();
        const deleted = await caches.delete(cacheName);
        expect(removed && deleted && await workers.getRegistration() === undefined);
        expect(!(await caches.has(cacheName)));
    }
    return "passed";
}

function testCanvas() {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 8;
    const context = canvas.getContext("2d");
    context.fillStyle = "#ff0000";
    context.fillRect(0, 0, 8, 8);
    const pixel = context.getImageData(0, 0, 1, 1).data;
    expect(pixel.join(",") === "255,0,0,255");
    return canvas;
}

function webgl() {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 8;
    const context = canvas.getContext("webgl");
    if (!context) return "unavailable";
    const pixel = new Uint8Array(4);
    context.clearColor(0, 1, 0, 1);
    context.clear(context.COLOR_BUFFER_BIT);
    context.readPixels(0, 0, 1, 1, context.RGBA, context.UNSIGNED_BYTE, pixel);
    expect(context.getError() === context.NO_ERROR && pixel.join(",") === "0,255,0,255");
    return "passed";
}

async function audio() {
    const OfflineAudio = globalThis.OfflineAudioContext || globalThis.webkitOfflineAudioContext;
    if (!OfflineAudio) return "unavailable";
    const context = new OfflineAudio(1, 512, 48_000);
    const oscillator = context.createOscillator();
    oscillator.connect(context.destination);
    oscillator.start();
    const rendered = await context.startRendering();
    expect(rendered.length === 512 && rendered.getChannelData(0).some(sample => Math.abs(sample) > 0.1));
    return "passed";
}

async function rtcTrackStop() {
    const canvas = testCanvas();
    if (!globalThis.RTCPeerConnection || typeof canvas.captureStream !== "function") {
        return "unavailable";
    }
    const stream = canvas.captureStream(0);
    const [track] = stream.getVideoTracks();
    expect(track?.readyState === "live");
    const peer = new RTCPeerConnection({iceServers: []});
    try {
        const sender = peer.addTrack(track, stream);
        const offer = await peer.createOffer();
        // An offer exercises the sender without starting ICE or connecting to a peer.
        expect(sender.track === track && offer.type === "offer" && offer.sdp.includes("m=video"));
        await sender.replaceTrack(null);
        track.stop();
        expect(sender.track === null && track.readyState === "ended");
    } finally {
        track.stop();
        peer.close();
    }
    return "passed";
}

(async () => {
    const checks = {
        secure_context: () => isSecureContext ? "passed" : "failed",
        manifest,
        worker,
        canvas_2d: () => { testCanvas(); return "passed"; },
        webgl,
        offline_audio: audio,
        rtc_track_stop: rtcTrackStop,
    };
    const results = await Promise.all(Object.entries(checks).map(async ([name, operation]) => [
        name, await check(operation),
    ]));
    window.ipc.postMessage(JSON.stringify({
        ...Object.fromEntries(results),
        pdf_viewer_flag: navigator.pdfViewerEnabled === true,
        install_prompt_property: "onbeforeinstallprompt" in window,
    }));
})();
