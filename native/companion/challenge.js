// CEF probe only. No native identity table or expected answers in this worker.
// The server owns the complete, launch-specific challenge set.
"use strict";
async function readChallenge(tabId, url) {
    const frames = await chrome.scripting.executeScript({
        target: {tabId, frameIds:[0]},
        world: "ISOLATED",
        args: [url],
        func: async expected => {
            if (top !== window || location.href !== expected) return null;
            const root = document.documentElement;
            for (let i = 0; i < 200; ++i) {
                const nonce = root.getAttribute("data-challenge");
                if (nonce !== null) {
                    root.removeAttribute("data-challenge");
                    return nonce;
                }
                await new Promise(resolve => setTimeout(resolve, 25));
            }
            return null;
        },
    });
    const [frame] = frames;
    if (frames.length !== 1 || frame?.frameId !== 0 || !frame.documentId ||
        typeof frame.result !== "string" || !/^[0-9a-f]{32}$/.test(frame.result)) {
        throw new Error("Missing challenge");
    }
    return [tabId, frame.documentId, frame.result];
}
