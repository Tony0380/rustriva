// Only injected into the hidden regular-profile import route fixture.
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("import-dialog");
    const settings = get("daily-settings-dialog");
    const action = get("import-action");
    const dismiss = get("import-dismiss");
    const duplicate = get("duplicate");
    const batches = get("import-batches");
    const title = get("import-title");
    const logo = get("logo");
    const deadline = performance.now() + 30000;
    const wake = new EventTarget();
    let acknowledged = "";
    window.acknowledgeImportCheck = name => {
        acknowledged = name;
        wake.dispatchEvent(new Event("ack"));
    };
    const failure = cause => Object.assign(new Error("Import route assertion failed."), { importCheckCause: cause });
    const check = (condition, cause) => {
        if (!condition) throw failure(cause);
    };
    // Hidden WebViews can throttle timers. Observe transitions directly and
    // keep the original deadline for the entire scenario.
    const wait = (condition, cause) => new Promise((resolve, reject) => {
        const observer = new MutationObserver(observe);
        const timer = setTimeout(expired, Math.max(0, deadline - performance.now()));
        function stop() {
            clearTimeout(timer);
            observer.disconnect();
            document.removeEventListener("focusin", observe);
            logo.removeEventListener("load", observe);
            wake.removeEventListener("ack", observe);
        }
        function expired() {
            stop();
            reject(failure(cause));
        }
        function observe() {
            if (performance.now() >= deadline) return expired();
            if (!condition()) return;
            stop();
            resolve();
        }
        observer.observe(document.documentElement, {
            attributes: true, childList: true, characterData: true, subtree: true,
        });
        document.addEventListener("focusin", observe);
        logo.addEventListener("load", observe);
        wake.addEventListener("ack", observe);
        observe();
    });
    const click = (id, name) => {
        const button = get(id);
        check(!button.disabled && button.getClientRects().length > 0, "control");
        if (name) check(button.textContent.trim() === name, "label");
        button.click();
    };
    const checkpoint = async name => {
        acknowledged = "";
        window.ipc.postMessage("import-routes:" + name);
        await wait(() => acknowledged === name, "await-checkpoint");
    };
    const en = {
        settings: "Settings", setup: "Choose settings", import: "Import files…",
        preview: "Import preview", cancel: "Cancel", apply: "Import to collection",
        favorites: "3 folders · 4 favorites · 1 link excluded",
        session: "2 windows · 4 tabs · 1 pinned tab · 1 group",
        coverage: "1 labeled window · 1 ambiguous window",
        applied: "Import 1 complete", history: "Import history", keep: "Keep import",
        undo: "Undo import 1?", undone: "Import 1 undone", receipt: "Undone",
    };
    const it = {
        settings: "Impostazioni", setup: "Scegli le impostazioni", import: "Importa file…",
        preview: "Anteprima importazione", cancel: "Annulla", copy: "Importa un’altra copia",
        favorites: "3 cartelle · 4 preferiti · 1 link escluso",
        session: "2 finestre · 4 schede · 1 scheda fissata · 1 gruppo",
        coverage: "1 finestra con etichetta · 1 finestra ambigua",
        applied: "Importazione 2 completata", history: "Cronologia importazioni",
        keep: "Mantieni importazione", undo: "Annullare l’importazione 2?",
        undone: "Importazione 2 annullata", receipt: "Annullata",
    };
    const view = async (kind, name, focus = title) => {
        await wait(() => dialog.open && dialog.dataset.view === kind && !dismiss.disabled, "await-import-view");
        check(!settings.open, "dialog-state");
        check(title.textContent === name, "label");
        check(document.activeElement === focus, "focus");
        check(dialog.getAttribute("aria-labelledby") === "import-title", "accessibility");
        check(dialog.getAttribute("aria-describedby") === "import-detail", "accessibility");
        check(!dialog.querySelector("a, img, iframe"), "content");
        check(!/Portal|University|Research|127\.0\.0\.1|https?:|\.html|\.json/.test(dialog.textContent), "content");
    };
    const route = async (entry, copy, history = false) => {
        check(!settings.open && !dialog.open, "dialog-state");
        if (entry === "setup") {
            click("daily-setup-open", copy.setup);
        } else {
            click("options");
            click("daily-settings", copy.settings);
        }
        await wait(() => settings.open, "await-settings");
        check(get("daily-settings-title").textContent === copy.settings, "label");
        check(document.activeElement === get("daily-settings-title"), "focus");
        check(!dialog.open, "dialog-state");
        click(history ? "daily-import-history" : "daily-import", history ? copy.history : copy.import);
        await view(history ? "history" : "preview", history ? copy.history : copy.preview);
    };
    const preview = async (entry, copy, repeated) => {
        await route(entry, copy);
        check(get("favorites-counts").textContent === copy.favorites, "preview-counts");
        check(get("session-counts").textContent === copy.session, "preview-counts");
        check(get("session-coverage").textContent === copy.coverage, "preview-counts");
        check(get("import-repeat").hidden === !repeated && !duplicate.checked, "duplicate-consent");
        check(action.textContent === (repeated ? copy.copy : copy.apply), "label");
        check(action.disabled === repeated, "duplicate-consent");
        check(dismiss.textContent === copy.cancel, "label");
    };
    const close = async () => {
        click("import-dismiss");
        await wait(() => !dialog.open, "await-close");
        await wait(() => !dialog.open && document.activeElement === get("options"), "await-close-focus");
    };
    const language = async locale => {
        click("language");
        await wait(() => document.documentElement.lang === locale, "await-language");
    };
    const apply = async copy => {
        click("import-action");
        check(action.disabled && dismiss.disabled, "busy-controls");
        await view("applied", copy.applied);
    };
    const undo = async (copy, row, name) => {
        const undoButton = () => {
            const button = batches.children[row]?.querySelector(".undo");
            check(button && !button.disabled, "history");
            return button;
        };
        check(batches.children.length === 2, "history");
        undoButton().click();
        await view("undo", copy.undo, dismiss);
        check(dismiss.textContent === copy.keep, "label");
        click("import-dismiss");
        await view("history", copy.history, undoButton());
        await checkpoint(name + "-keep");
        undoButton().click();
        await view("undo", copy.undo, dismiss);
        click("import-action");
        await view("undone", copy.undone);
        await checkpoint(name + "-undone");
        click("import-action", copy.history);
        await view("history", copy.history);
        check(batches.children[row]?.querySelector("span")?.textContent === copy.receipt, "history");
        check(!batches.children[row].querySelector("button"), "history");
        await close();
    };

    await wait(() => get("tabs").childElementCount === 1 && logo.naturalWidth > 0, "await-initial");
    check(document.documentElement.lang === "en" && !get("url").value && !dialog.open && !settings.open, "desktop-state");
    await checkpoint("launch");
    await preview("setup", en, false);
    await checkpoint("setup-en-preview");
    await close();
    await checkpoint("setup-en-cancel");
    await preview("settings", en, false);
    await checkpoint("settings-en-preview");
    await apply(en);
    await checkpoint("settings-en-applied");
    await close();

    await language("it");
    await preview("settings", it, true);
    await checkpoint("settings-it-preview");
    await close();
    await checkpoint("settings-it-cancel");
    await preview("setup", it, true);
    click("duplicate");
    check(!action.disabled, "duplicate-consent");
    click("duplicate");
    check(action.disabled, "duplicate-consent");
    await checkpoint("setup-it-preview");
    click("duplicate");
    await apply(it);
    await checkpoint("setup-it-applied");
    await close();

    await route("settings", it, true);
    await undo(it, 0, "settings-it");
    await language("en");
    await route("setup", en, true);
    check(batches.firstElementChild?.querySelector("span")?.textContent === en.receipt, "history");
    await undo(en, 1, "setup-en");
    check(!get("url").value && get("tabs").childElementCount === 1 && !document.querySelector("main").hidden, "desktop-state");
    window.ipc.postMessage("import-routes:complete");
})().catch(error => window.ipc.postMessage("import-routes:failed:" + (error?.importCheckCause ?? "toolbar")));
