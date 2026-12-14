// Only injected into --check-import. Exercise the real toolbar and native
// messages through the DOM. Rust supplies both files and verifies the store.
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("import-dialog");
    const batches = get("import-batches");
    const action = get("import-action");
    const dismiss = get("import-dismiss");
    const check = condition => {
        if (!condition) throw new Error("Import check failed.");
    };
    const deadline = performance.now() + 25000;
    const wait = async condition => {
        while (!condition()) {
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const focused = id => document.activeElement === get(id);
    const key = (key, options = {}) => !document.activeElement.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options })
    );
    const expect = async view => {
        await wait(() => dialog.open && dialog.dataset.view === view && !dismiss.disabled);
        check(dialog.getAttribute("aria-labelledby") === "import-title");
        check(dialog.getAttribute("aria-describedby") === "import-detail");
        check(focused(["undo", "confirm"].includes(view) ? "import-dismiss" : "import-title"));
        if (view === "items" || view === "confirm") {
            check(!/\/lectures|\/exercises|\?x=|\.html|\.json|University|Research/.test(dialog.textContent));
            check(!dialog.querySelector("a, img, iframe"));
            for (const site of dialog.querySelectorAll('bdi[dir="ltr"]')) {
                check(/^http:\/\/127\.0\.0\.1:\d+$/.test(site.textContent));
            }
        } else {
            check(!/Portal|University|Research|example\.|127\.0\.0\.1|https?:|\.html|\.json/.test(dialog.textContent));
        }
        check(dialog.scrollWidth <= dialog.clientWidth + 1);
    };
    const open = async view => {
        check(!dialog.open);
        get("options").click();
        const command = get(view === "preview" ? "preview" : "import-history");
        check(!command.disabled && command.offsetWidth > 0);
        command.click();
        await expect(view);
    };
    const close = async escape => {
        if (escape) check(key("Escape"));
        else dismiss.click();
        await wait(() => !dialog.open && focused("options"));
    };
    const apply = async title => {
        check(!action.disabled);
        action.click();
        check(action.disabled && dismiss.disabled);
        await expect("applied");
        check(get("import-title").textContent === title);
        action.click();
        await expect("history");
    };
    const undo = async (index, title, result) => {
        const button = batches.children[index].querySelector(".undo");
        check(button.getAttribute("aria-label").includes(batches.children[index].querySelector("strong").textContent));
        button.click();
        await expect("undo");
        check(get("import-title").textContent === title && !get("import-summary").hidden);
        check(dismiss.getAttribute("aria-describedby") === "import-title import-detail");
        dismiss.click();
        check(document.activeElement === batches.children[index].querySelector(".undo"));
        document.activeElement.click();
        await expect("undo");
        action.click();
        await expect("undone");
        check(get("import-title").textContent === result);
        action.click();
        await expect("history");
    };
    const browseAndCancel = async (title, cancel) => {
        const browse = batches.firstElementChild.querySelector(".browse");
        check(browse.getAttribute("aria-label").includes(title));
        browse.click();
        await expect("items");
        const items = get("import-items");
        check(get("import-title").textContent === title && items.children.length === 8);
        check(get("import-pages").hidden && items.querySelectorAll('bdi[dir="ltr"]').length === 8);
        check(items.children[1].textContent.includes("Cafés & museums"));
        check(items.children[4].textContent.includes("Portal") && items.children[7].textContent.includes("Portal"));
        items.children[5].querySelector("button").click();
        await expect("confirm");
        check(dismiss.textContent === cancel && get("import-selection").textContent.includes("Lectures"));
        check(!dialog.textContent.includes("Portal") && !items.childElementCount);
        dismiss.click();
        check(document.activeElement === items.children[5].querySelector("button"));
        check(get("import-selection").hidden && !get("import-selection").textContent);
        action.click();
        await expect("history");
    };
    await wait(() => get("tabs").childElementCount === 1 && get("logo").naturalWidth > 0);
    check(document.documentElement.lang === "en" && !get("url").value);
    await open("preview");
    check(get("favorites-counts").textContent === "3 folders · 4 favorites · 1 link excluded");
    check(get("session-counts").textContent === "2 windows · 4 tabs · 1 pinned tab · 1 group");
    check(get("session-coverage").textContent === "1 labeled window · 1 ambiguous window");
    check(get("import-repeat").hidden && action.textContent === "Import to collection");
    check(!key("Escape", { isComposing: true }) && dialog.open);
    check(key("Tab", { shiftKey: true }) && document.activeElement === action);
    check(key("Tab") && document.activeElement === dismiss);
    key("t", navigator.platform.startsWith("Mac") ? { metaKey: true } : { ctrlKey: true });
    await close(true);
    await open("history");
    check(!batches.childElementCount && batches.hidden && get("tabs").childElementCount === 1);
    await close();

    await open("preview");
    await apply("Import 1 complete");
    check(batches.children.length === 1 && batches.querySelector("strong").textContent === "Import 1");
    check(batches.querySelector("button") && batches.textContent.includes("3 folders · 4 favorites · 2 windows · 4 tabs"));
    await browseAndCancel("Import 1", "Cancel");
    await close();
    get("language").click();
    await wait(() => document.documentElement.lang === "it");
    await open("preview");
    check(get("favorites-counts").textContent === "3 cartelle · 4 preferiti · 1 link escluso");
    check(get("session-counts").textContent === "2 finestre · 4 schede · 1 scheda fissata · 1 gruppo");
    check(get("session-coverage").textContent === "1 finestra con etichetta · 1 finestra ambigua");
    check(!get("import-repeat").hidden && !get("duplicate").checked && action.disabled);
    check(action.textContent === "Importa un’altra copia");
    get("duplicate").click();
    check(!action.disabled);
    get("duplicate").click();
    check(action.disabled);
    get("duplicate").click();
    await apply("Importazione 2 completata");
    check(batches.children.length === 2 && batches.querySelectorAll(".undo").length === 2
        && batches.querySelectorAll(".browse").length === 2);
    check(batches.querySelector("strong").textContent === "Importazione 2");
    await browseAndCancel("Importazione 2", "Annulla");
    await undo(0, "Annullare l’importazione 2?", "Importazione 2 annullata");
    check(batches.firstElementChild.textContent.includes("Annullata") && !batches.firstElementChild.querySelector("button"));
    check(batches.lastElementChild.querySelector("button"));
    await close();
    get("language").click();
    await wait(() => document.documentElement.lang === "en");
    await open("history");
    check(batches.children.length === 2 && batches.firstElementChild.textContent.includes("Undone"));
    await undo(1, "Undo import 1?", "Import 1 undone");
    check(batches.children.length === 2 && !batches.querySelector("button"));
    for (const row of batches.children) check(row.querySelector("span").textContent === "Undone");
    await close();
    check(!get("url").value && get("tabs").childElementCount === 1 && !document.querySelector("main").hidden);
    window.ipc.postMessage("import-ok");
})().catch(() => window.ipc.postMessage("import-failed"));
