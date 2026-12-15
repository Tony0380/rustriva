const runtime = globalThis.browser?.runtime ?? globalThis.chrome?.runtime;
const challenge = location.hash.slice(1);

async function observeWorker() {
    if (!runtime || !/^[0-9a-f]{32}$/.test(challenge)) {
        document.title = "worker-runtime-unavailable";
        return;
    }
    document.title = "worker-request-pending";
    try {
        const reply = await runtime.sendMessage(challenge);
        document.title = typeof reply === "string" && reply.endsWith(":" + challenge)
            ? reply : "worker-reply-invalid";
    } catch {
        document.title = "worker-message-failed";
    }
}

void observeWorker();
