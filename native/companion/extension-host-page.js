const runtime = globalThis.browser?.runtime ?? globalThis.chrome.runtime;
const challenge = location.hash.slice(1);

runtime.sendMessage(challenge).then(reply => {
    if (typeof reply === "string" && reply.endsWith(":" + challenge)) {
        document.title = reply;
    }
}).catch(() => {
    document.title = "worker-message-failed";
});
