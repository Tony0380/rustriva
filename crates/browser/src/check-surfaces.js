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
    const close = async () => {
        get("desktop-surface-close").click();
        await wait(() => !dialog.open);
    };

    await wait(loaded);
    const first = state.active;
    const url = current().address;
    const visitAddress = new URL("/article", url).href;
    const language = state.language;
    const otherLanguage = language === "it" ? "en" : "it";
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
    await close();

    surfaceStage = "history";
    const historyCopy = {
        en: {
            title: "History", visit: "Visit", open: "Open in new tab", clear: "Clear history…",
            question: "Clear this profile’s history?", confirm: "Clear history", cancel: "Cancel",
            stale: "History changed. Review the updated entries before trying again.",
            empty: "No pages in this profile’s history.",
        },
        it: {
            title: "Cronologia", visit: "Visita", open: "Apri in una nuova scheda", clear: "Cancella cronologia…",
            question: "Cancellare la cronologia di questo profilo?", confirm: "Cancella cronologia", cancel: "Annulla",
            stale: "La cronologia è cambiata. Controlla l’elenco aggiornato prima di riprovare.",
            empty: "La cronologia di questo profilo è vuota.",
        },
    };
    const heading = get("desktop-surface-heading");
    const status = get("desktop-surface-status");
    const clear = get("desktop-clear");
    const historyReady = () => dialog.open && dialog.dataset.kind === "history" && !dialog.hasAttribute("aria-busy");
    const switchLanguage = async locale => {
        if (state.language !== locale) get("language").click();
        await wait(() => state.language === locale && document.documentElement.lang === locale);
    };
    const openHistory = async (count, copy) => {
        // A native visit can commit after the title arrives. Read another real
        // snapshot if the dialog was opened while that visit was still pending.
        while (performance.now() < deadline) {
            get("desktop-view").click();
            const history = get("desktop-history");
            if (history.textContent !== copy.title || history.disabled || get("desktop-tools").hidden) {
                throw new Error("History menu did not match the language");
            }
            history.click();
            await wait(historyReady);
            if (entries().length === count) return;
            if (entries().length > count || status.textContent) break;
            await close();
        }
        throw new Error("Unexpected number of committed visits");
    };
    const verifyHistory = (count, copy) => {
        const rows = [...entries()];
        if (!historyReady() || state.profile !== 1 || heading.textContent !== copy.title
            || clear.hidden || clear.disabled || clear.textContent !== copy.clear || rows.length !== count
            || !rows.every((row, index) => {
                const visit = copy.visit + " " + (index + 1);
                const open = row.querySelector("button");
                return row.querySelector('bdi[dir="ltr"]')?.textContent === visitAddress
                    && row.querySelector(".desktop-history-title span")?.textContent === visit
                    && open?.textContent === copy.open && open.getAttribute("aria-label")?.endsWith(" · " + visit);
            })) {
            throw new Error("Unexpected history projection");
        }
    };
    for (const locale of [language, otherLanguage]) {
        await switchLanguage(locale);
        const copy = historyCopy[locale];
        await openHistory(2, copy);
        verifyHistory(2, copy);
        if (locale === language) await close();
    }

    const before = state.tabs.map(tab => tab.id);
    const splitActive = state.active;
    entries()[0].querySelector("button").click();
    await wait(() => !dialog.open && loaded() && state.tabs.length === 4 && state.desktop.split === null);
    if (before.includes(state.active) || state.tabs.slice(0, -1).some((tab, index) => tab.id !== before[index])
        || current().address !== visitAddress || !state.tabs.filter(tab => tab.id === first || tab.id === splitActive)
            .every(tab => tab.address === url)) {
        throw new Error("History did not open the sanitized address in a new tab");
    }

    surfaceStage = "clear";
    const confirmClear = copy => {
        clear.click();
        if (dialog.dataset.kind !== "confirm-history" || heading.textContent !== copy.question
            || clear.textContent !== copy.confirm || get("desktop-surface-close").textContent !== copy.cancel
            || document.activeElement !== get("desktop-surface-close")) {
            throw new Error("Missing localized history confirmation");
        }
    };
    for (const locale of [otherLanguage, language]) {
        await switchLanguage(locale);
        const copy = historyCopy[locale];
        await openHistory(3, copy);
        verifyHistory(3, copy);
        act("history_clear", { revision: "0" });
        await wait(() => status.textContent === copy.stale);
        verifyHistory(3, copy);
        confirmClear(copy);
        get("desktop-surface-close").click();
        verifyHistory(3, copy);
        if (locale === otherLanguage) await close();
    }
    confirmClear(historyCopy[language]);
    clear.click();
    await wait(() => historyReady() && !entries().length && clear.hidden
        && get("desktop-surface-body").querySelector(".desktop-empty")?.textContent === historyCopy[language].empty);
    await close();
    window.ipc.postMessage("surfaces-ok");
})().catch(() => window.ipc.postMessage("surfaces-failed:" + surfaceStage));
