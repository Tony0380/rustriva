const runtime = globalThis.browser?.runtime ?? globalThis.chrome.runtime;

runtime.onMessage.addListener((challenge, _sender, reply) => {
    if (typeof challenge !== "string" || !/^[0-9a-f]{32}$/.test(challenge)) {
        return;
    }
    if (typeof ServiceWorkerGlobalScope !== "undefined" && self instanceof ServiceWorkerGlobalScope) {
        reply(`worker:${runtime.getManifest().version}:${challenge}`);
    }
});
