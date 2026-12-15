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
    const deadline = performance.now() + 30000;
    const check = condition => {
        if (!condition) throw new Error("Import route assertion failed.");
    };
    const wait = async condition => {
        while (!condition()) {
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 25));
        }
    };
    const click = (id, name) => {
        const button = get(id);
        check(!button.disabled && button.getClientRects().length > 0);
        if (name) check(button.textContent.trim() === name);
        button.click();
    };
    const checkpoint = async name => {
        window.importCheckAck = "";
        window.ipc.postMessage("import-routes:" + name);
        await wait(() => window.importCheckAck === name);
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
        await wait(() => dialog.open && dialog.dataset.view === kind && !dismiss.disabled);
        check(!settings.open && title.textContent === name && document.activeElement === focus);
        check(dialog.getAttribute("aria-labelledby") === "import-title");
        check(dialog.getAttribute("aria-describedby") === "import-detail");
        check(!dialog.querySelector("a, img, iframe"));
        check(!/Portal|University|Research|127\.0\.0\.1|https?:|\.html|\.json/.test(dialog.textContent));
    };
    const route = async (entry, copy, history = false) => {
        check(!settings.open && !dialog.open);
        if (entry === "setup") {
            click("daily-setup-open", copy.setup);
        } else {
            click("options");
            click("daily-settings", copy.settings);
        }
        await wait(() => settings.open);
        check(get("daily-settings-title").textContent === copy.settings);
        check(document.activeElement === get("daily-settings-title") && !dialog.open);
        click(history ? "daily-import-history" : "daily-import", history ? copy.history : copy.import);
        await view(history ? "history" : "preview", history ? copy.history : copy.preview);
    };
    const preview = async (entry, copy, repeated) => {
        await route(entry, copy);
        check(get("favorites-counts").textContent === copy.favorites);
        check(get("session-counts").textContent === copy.session);
        check(get("session-coverage").textContent === copy.coverage);
        check(get("import-repeat").hidden === !repeated && !duplicate.checked);
        check(action.textContent === (repeated ? copy.copy : copy.apply) && action.disabled === repeated);
        check(dismiss.textContent === copy.cancel);
    };
    const close = async () => {
        click("import-dismiss");
        await wait(() => !dialog.open && document.activeElement === get("options"));
    };
    const language = async locale => {
        click("language");
        await wait(() => document.documentElement.lang === locale);
    };
    const apply = async copy => {
        click("import-action");
        check(action.disabled && dismiss.disabled);
        await view("applied", copy.applied);
    };
    const undo = async (copy, row, name) => {
        const undoButton = () => batches.children[row].querySelector(".undo");
        check(batches.children.length === 2);
        undoButton().click();
        await view("undo", copy.undo, dismiss);
        check(dismiss.textContent === copy.keep);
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
        check(batches.children[row].querySelector("span").textContent === copy.receipt);
        check(!batches.children[row].querySelector("button"));
        await close();
    };

    await wait(() => get("tabs").childElementCount === 1 && get("logo").naturalWidth > 0);
    check(document.documentElement.lang === "en" && !get("url").value && !dialog.open && !settings.open);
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
    check(!action.disabled);
    click("duplicate");
    check(action.disabled);
    await checkpoint("setup-it-preview");
    click("duplicate");
    await apply(it);
    await checkpoint("setup-it-applied");
    await close();

    await route("settings", it, true);
    await undo(it, 0, "settings-it");
    await language("en");
    await route("setup", en, true);
    check(batches.firstElementChild.querySelector("span").textContent === en.receipt);
    await undo(en, 1, "setup-en");
    check(!get("url").value && get("tabs").childElementCount === 1 && !document.querySelector("main").hidden);
    window.ipc.postMessage("import-routes:complete");
})().catch(() => window.ipc.postMessage("import-routes:failed"));
