// Only injected into --check-open. The parent counts requests before it
// releases the confirmation button, independently of the browser process.
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("import-dialog");
    const deadline = performance.now() + 30000;
    const expect = async view => {
        while (!dialog.open || dialog.dataset.view !== view || get("import-dismiss").disabled) {
            if (performance.now() > deadline) throw new Error("Missing review state.");
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    get("options").click();
    get("preview").click();
    await expect("preview");
    get("import-action").click();
    await expect("applied");
    get("import-action").click();
    await expect("history");
    document.querySelector("#import-batches .browse").click();
    await expect("items");
    document.querySelector("#import-items > li:nth-child(6) button").click();
    await expect("confirm");
    window.ipc.postMessage("reviewed");
    await expect("opened");
    window.ipc.postMessage("open-ok");
})().catch(() => window.ipc.postMessage("open-error"));
