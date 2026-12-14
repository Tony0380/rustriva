// Injected into the bundled toolbar for an isolated desktop check.
let surfaceStage = "start";
(async () => {
    const get = id => document.getElementById(id);
    const act = (operation, args = {}) => send("desktop", { operation, ...args });
    const deadline = performance.now() + 24000;
    const wait = async condition => {
        while (!condition()) {
            if (performance.now() > deadline) throw new Error("Desktop surfaces deadline");
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const current = () => state.tabs.find(tab => tab.id === state.active);
    const loaded = () => state?.live && current().title === "Synthetic article";
    const dialog = get("desktop-surface");
    const entries = () => document.querySelectorAll("#desktop-history-list li");

    await wait(loaded);
    const first = state.active;
    const url = current().address;
    get("add").click();
    await wait(() => !state.live && state.active !== first);
    send("navigate", { url });
    await wait(loaded);

    surfaceStage = "split";
    get("desktop-view").click();
    get("desktop-vertical").click();
    await wait(() => state.desktop.vertical && document.body.classList.contains("desktop-vertical"));
    get("desktop-view").click();
    const split = get("desktop-split");
    split.value = String(first);
    split.dispatchEvent(new Event("change"));
    await wait(() => state.desktop.split === first);
    window.ipc.postMessage("surfaces-project");
    await wait(() => window.surfacesProjected === true);

    surfaceStage = "reader";
    get("desktop-view").click();
    get("desktop-reader").click();
    await wait(() => dialog.open && dialog.dataset.kind === "reader"
        && get("desktop-surface-body").textContent.includes("Readable fixture paragraph"));
    const text = get("desktop-surface-body").textContent;
    if (!text.includes("Synthetic article") || !text.includes("Readable fixture paragraph") || text.includes("Ignore this form")) {
        throw new Error("Unexpected reader text");
    }
    get("desktop-surface-close").click();
    await wait(() => !dialog.open);

    surfaceStage = "history";
    get("desktop-view").click();
    get("desktop-history").click();
    await wait(() => dialog.open && dialog.dataset.kind === "history" && entries().length === 2);
    if (![...entries()].every(row => row.textContent.includes("/article") && !row.textContent.includes("sample=1"))) {
        throw new Error("Unexpected history addresses");
    }
    entries()[0].querySelector("button").click();
    await wait(() => !dialog.open && loaded() && state.tabs.length === 4 && state.desktop.split === null);
    get("desktop-view").click();
    get("desktop-history").click();
    await wait(() => dialog.open && entries().length === 3);

    surfaceStage = "clear";
    act("history_clear", { revision: "0" });
    await wait(() => get("desktop-surface-status").textContent.includes("changed"));
    if (entries().length !== 3) throw new Error("Stale history cleared");
    get("desktop-clear").click();
    if (dialog.dataset.kind !== "confirm-history") throw new Error("Missing confirmation");
    get("desktop-clear").click();
    await wait(() => dialog.open && dialog.dataset.kind === "history" && !entries().length);
    get("desktop-surface-close").click();
    await wait(() => !dialog.open);
    window.ipc.postMessage("surfaces-ok");
})().catch(() => window.ipc.postMessage("surfaces-failed:" + surfaceStage));
