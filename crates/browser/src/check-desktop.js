// Injected only into a disposable regular profile after the first fixture load.
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("favorites-dialog");
    const list = get("favorite-list");
    const primary = navigator.platform.startsWith("Mac") ? { metaKey: true } : { ctrlKey: true };
    const check = condition => {
        if (!condition) throw new Error("Desktop check failed.");
    };
    const deadline = performance.now() + 25000;
    const wait = async condition => {
        while (!condition()) {
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const key = (key, options = {}) => check(!document.activeElement.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options })
    ));
    const ready = () => dialog.open && !get("favorites-close").disabled;
    const loaded = () => state.live && state.tabs.at(-1).id === state.active
        && state.tabs.at(-1).title === "Synthetic favorite";
    await wait(() => state?.tabs.length === 2 && state.canBookmark && loaded());
    const original = state.active;
    const url = state.tabs.at(-1).address;
    key("d", primary);
    await wait(() => ready() && list.childElementCount === 1);
    check(list.querySelector("bdi").textContent === "Synthetic favorite");
    check(list.querySelector('bdi[dir="ltr"]').textContent === url && state.tabs.length === 2);
    list.querySelector(".favorite-open").click();
    await wait(() => !dialog.open && state.tabs.length === 3 && loaded());
    check(state.active !== original && state.tabs[1].id === original && state.tabs.at(-1).address === url);
    key("O", { ...primary, shiftKey: true });
    await wait(() => ready() && list.childElementCount === 1);
    list.querySelector(".favorite-rename").click();
    check(document.activeElement === get("favorite-title"));
    get("favorite-title").value = "Renamed favorite";
    get("favorite-save").click();
    await wait(() => ready() && list.querySelector("bdi")?.textContent === "Renamed favorite");
    list.querySelector(".favorite-remove").click();
    check(document.activeElement === get("favorites-close") && !get("favorite-confirm").hidden);
    get("favorite-confirm").click();
    await wait(() => ready() && !list.childElementCount && !get("favorites-empty").hidden);
    key("Escape");
    await wait(() => !dialog.open);
    check(state.tabs.length === 3 && loaded());
    window.ipc.postMessage("desktop-ok");
})().catch(() => window.ipc.postMessage("desktop-error"));
