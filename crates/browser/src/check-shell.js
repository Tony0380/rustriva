// Runs in the bundled, isolated test toolbar only.
(async () => {
    const wait = async check => {
        while (!check()) await new Promise(resolve => setTimeout(resolve, 40));
    };
    const get = id => document.getElementById(id);
    const focused = id => document.activeElement === get(id);
    const name = node => node.getAttribute("aria-label");
    const primary = navigator.platform.startsWith("Mac") ? { metaKey: true } : { ctrlKey: true };
    const key = (key, options = {}) => !document.activeElement.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options })
    );
    const check = condition => {
        if (!condition) throw new Error("Toolbar check failed.");
    };
    const pick = index => get("tabs").children[index].querySelector(".choose");
    const select = async (index, shortcut, modifiers) => {
        check(key(shortcut, modifiers));
        await wait(() => pick(index).getAttribute("aria-pressed") === "true");
        check(document.activeElement === pick(index));
        for (const [i, tab] of Array.from(get("tabs").children).entries()) {
            check(pick(i).getAttribute("aria-pressed") === String(i === index));
            check(pick(i).tabIndex === (i === index ? 0 : -1));
            check(tab.querySelector(".close").tabIndex === pick(i).tabIndex);
        }
    };
    await wait(() => get("tabs").childElementCount === 1 && get("logo").naturalWidth > 0);
    check(focused("address") && name(get("tabs")) === "Tabs");
    check(get("workspaces").querySelector('[value="delete"]').disabled);
    get("options").click();
    check(focused("compact") && get("preview").offsetWidth > 0 && !get("preview").disabled);
    check(get("preview").textContent === "Preview import…");
    check(get("import-history").offsetWidth > 0 && name(get("import-history")) === "Import history");
    const regular = state;
    check(get("windows").hidden);
    window.render({ ...regular, agent: true });
    check(get("windows").hidden && get("preview").disabled && get("import-history").disabled && get("save").hidden);
    window.renderImport({ kind: "history", batches: [] });
    check(!get("import-dialog").open);
    window.render(regular);
    check(key("Escape") && focused("options"));
    // These local snapshots never send a window action to the legacy host.
    const desk = { ...regular, profile: 1, windowId: 7, persistence: "applied",
        favoriteEnabled: true, canBookmark: false, canMoveTab: false, canMoveWorkspace: false,
        windows: [{ id: 7, active: true, closed: false }, { id: 12, active: false, closed: false }] };
    const favorite = { id: "9223372036854775807", title: "<i>sample</i>", url: "https://example.test/one" };
    const favorites = { revision: "11", entries: [favorite, { ...favorite, id: "3" }], canAdd: true };
    const dialog = get("favorites-dialog");
    const list = get("favorite-list");
    for (const [mode, text] of [["private", "Private"], ["isolated", "Isolated"]]) {
        window.render({ ...desk, [mode]: true });
        check(get("windows").hidden && !get("session-mode").hidden && get("session-mode").textContent === text);
        check(get("save").disabled && get("preview").disabled && get("import-history").disabled);
        window.renderImport({ kind: "history", batches: [] });
        check(!get("import-dialog").open);
        window.renderFavorites(favorites);
        check(!dialog.open && get("favorites").hidden);
    }
    window.render({ ...desk, managed: true, compactManaged: true, favoriteEnabled: false, importsEnabled: false });
    check(!get("managed").hidden && name(get("windows")).includes("Managed by policy"));
    check(get("compact").disabled && get("favorites").disabled && get("preview").disabled && get("import-history").disabled);
    check(key("d", primary) && get("message").dataset.code === "policyDenied");
    check(key("O", { ...primary, shiftKey: true }) && !dialog.open);
    get("options").click();
    check(get("help").hidden && focused("cancel") && key("Escape"));
    window.render(desk);
    check(get("managed").hidden && !get("compact").disabled && !get("favorites").disabled);
    check(key("d", primary) && get("message").dataset.code === "favoriteNeedsPage");
    check(!key("o", primary) && !key("d", { ...primary, shiftKey: true }));
    check(key("F6") && focused("url") && key("F6") && focused("address"));
    window.browserShortcut("address");
    check(focused("url"));
    window.renderFavorites({ revision: "0", entries: [], canAdd: false });
    check(dialog.open && focused("favorites-title") && get("favorite-add").disabled && !get("favorites-empty").hidden);
    check(key("Tab") && focused("favorites-close"));
    window.browserShortcut("new");
    window.browserShortcut("address");
    check(focused("favorites-close"));
    window.renderFavorites(null);
    check(focused("favorites") && !dialog.open);
    window.render({ ...desk, canBookmark: true });
    window.renderFavorites(favorites);
    check(list.children.length === 2 && !get("favorite-add").disabled);
    check(list.textContent.includes(favorite.title) && !dialog.querySelector("i, img, a, iframe"));
    check(!dialog.textContent.includes(favorite.id) && list.querySelector(".favorite-open").textContent === "Open in new tab");
    check(key("Tab", { shiftKey: true }) && focused("favorites-close"));
    check(key("Tab") && focused("favorite-add"));
    const rename = list.children[1].querySelector(".favorite-rename");
    rename.click();
    check(focused("favorite-title") && get("favorite-title").value === favorite.title);
    for (const invalid of ["  ", "a\u0001b", "x".repeat(257)]) {
        get("favorite-title").value = invalid;
        get("favorite-save").click();
        check(get("favorite-title").getAttribute("aria-invalid") === "true" && focused("favorite-title"));
    }
    check(!key("Escape", { isComposing: true }) && key("Escape") && document.activeElement === rename);
    const removeFavorite = list.children[1].querySelector(".favorite-remove");
    removeFavorite.click();
    check(focused("favorites-close") && get("favorites-close").textContent === "Cancel");
    check(key("Tab", { shiftKey: true }) && focused("favorite-confirm"));
    check(key("Escape") && document.activeElement === removeFavorite);
    removeFavorite.click();
    window.renderFavorites({ ...favorites, error: "stale" });
    check(get("favorite-confirm").hidden && !get("favorite-refresh").hidden && list.hidden);
    check(get("favorite-status").textContent.includes("Refresh") && get("favorite-add").disabled);
    window.renderFavorites({ ...favorites, error: "denied" });
    check(get("favorite-status").textContent.includes("policy") && list.hidden && get("favorite-refresh").hidden);
    // Simulate host replies without dispatching a write from the legacy check window.
    const capacity = Array.from({ length: 256 }, (_, i) => ({ ...favorite, id: String(i + 1) }));
    window.renderFavorites({ revision: "255", entries: capacity.slice(0, -1), canAdd: true });
    check(!get("favorite-add").disabled && list.childElementCount === 255);
    favoritePending = { operation: "add" };
    window.renderFavorites({ revision: "256", entries: capacity, canAdd: false });
    check(get("favorite-status").textContent === "Page added to favorites." && list.childElementCount === 256);
    check(get("favorite-add").disabled && !list.lastChild.querySelector(".favorite-rename").disabled);
    capacity[255] = { ...capacity[255], title: "Last item" };
    favoritePending = { operation: "rename" };
    window.renderFavorites({ revision: "257", entries: capacity, canAdd: false });
    check(get("favorite-status").textContent === "Favorite renamed." && list.lastChild.textContent.includes("Last item"));
    window.renderFavorites({ revision: "257", entries: capacity, canAdd: false, error: "full" });
    check(get("favorite-status").textContent.includes("Delete") && !list.hidden && get("favorite-add").disabled);
    get("favorite-add").click();
    check(!favoritePending && list.childElementCount === 256 && !list.lastChild.querySelector(".favorite-remove").disabled);
    window.renderFavorites({ ...favorites, error: "synthetic-private-value" });
    check(!dialog.textContent.includes("synthetic-private-value") && !get("favorite-refresh").hidden);
    window.renderFavorites(null);
    check(!list.childElementCount && !dialog.textContent.includes(favorite.url) && !get("favorite-title").value);
    window.render({ ...desk, windows: [desk.windows[0]] });
    check(!get("windows").hidden && name(get("windows")).includes("Profile 1 · Window 7 · Active"));
    check(get("session-mode").hidden && !get("save").disabled && !get("preview").disabled);
    get("windows").click();
    check(get("window-forget").disabled && get("window-focus").disabled && get("window-move").disabled
        && get("window-workspace").disabled);
    check(focused("window-new") && name(get("window-profile")) === "Open profile 2");
    check(document.querySelector("header").offsetHeight === 94);
    window.render(desk);
    check(!get("window-forget").disabled && !get("window-focus").disabled && get("window-move").disabled);
    check(get("window-focus").options.length === 2 && get("window-focus").options[1].value === "12");
    window.render({ ...desk, canMoveTab: true, canMoveWorkspace: true,
        windows: [desk.windows[0], { ...desk.windows[1], closed: true }] });
    check(get("window-focus").options[1].textContent === "Reopen window 12");
    check(get("window-workspace").disabled && get("window-move").disabled && get("window-workspace").options.length === 1);
    get("window-forget").click();
    check(focused("cancel") && !get("forget-confirm").hidden && get("window-question").textContent.includes("7"));
    check(key("Escape") && focused("windows"));
    window.render({ ...desk, persistence: "dirty" });
    check(focused("window-repair") && !get("window-rollback").hidden && get("save").disabled);
    get("window-rollback").click();
    check(focused("cancel") && !get("rollback-confirm").hidden && get("forget-confirm").hidden);
    window.render({ ...desk, persistence: "uncertain" });
    check(get("window-confirm").hidden && get("window-rollback").hidden && focused("window-repair"));
    check(get("persistence").textContent === "Save unconfirmed" && !key("t", primary));
    window.render({ ...desk, persistence: "saved" });
    check(get("window-rollback").hidden && get("persistence").textContent === "Saved, apply pending");
    window.render(regular);
    check(get("windows").hidden && get("window-actions").hidden && !get("save").disabled);
    // Scripted presentation only. The separate import check crosses the native boundary.
    const errorView = (code, title, action) => {
        window.renderImport({ kind: "error", error: code });
        check(get("import-dialog").open && get("import-title").textContent === title);
        check(focused("import-title") && get("import-action").textContent === action);
        check(get("import-summary").hidden && get("import-batches").hidden);
        window.renderImport(null);
        check(focused("options"));
    };
    errorView("conflict", "Couldn’t undo this import", "Import history");
    errorView("stale", "Preview out of date", "Choose files…");
    errorView("staleUndo", "Refresh import history", "Import history");
    errorView("uncertain", "Check import history", "Import history");
    errorView("synthetic-private-value", "Import unavailable", "Import history");
    check(!get("import-dialog").textContent.includes("synthetic-private-value"));
    window.renderImport({ kind: "preview", token: "synthetic", duplicate: false,
        summary: { has_favorites: true, has_session: false, folders: 0, favorites: 0, skipped: 1 } });
    check(get("favorites-counts").textContent === "0 folders · 0 favorites · 1 link excluded");
    check(get("session-counts").textContent === "No file selected" && get("import-action").disabled);
    window.renderImport(null);
    const item = { token: "hidden-handle", kind: "favorite", title: "<i>sample</i>", origin: "https://example.test" };
    window.renderImport({ kind: "items", number: 2, items: Array(100).fill(item), previous: null,
        next: "next-handle", start: 1, total: 130, unavailable: 2 });
    check(!get("import-pages").hidden && get("import-previous").disabled && !get("import-next").disabled);
    check(get("import-range").textContent === "1–100 of 130" && get("import-limits").textContent.includes("2 addresses"));
    check(get("import-items").textContent.includes(item.title) && !get("import-items").querySelector("i, a"));
    check(!get("import-dialog").textContent.includes("handle") && get("import-body").tabIndex === 0);
    get("import-items").lastElementChild.querySelector("button").click();
    check(focused("import-dismiss") && !get("import-selection").querySelector("i, a"));
    check(get("import-items").hidden && get("import-selection").textContent.includes(item.origin));
    check(key("Tab", { shiftKey: true }) && focused("import-action"));
    get("import-dismiss").click();
    check(document.activeElement === get("import-items").lastElementChild.querySelector("button"));
    window.renderImport({ kind: "items", number: 3, items: [], start: 0, total: 0, unavailable: 1 });
    check(get("import-items").hidden && get("import-pages").hidden && get("import-limits").textContent.includes("One address"));
    window.renderImport({ kind: "opened" });
    check(get("import-title").textContent === "Page opened" && get("import-limits").hidden);
    window.renderImport(null);
    get("new-workspace").click();
    check(focused("name") && get("location").hidden);
    get("name").value = "   ";
    get("creator").requestSubmit();
    check(focused("name") && get("name").getAttribute("aria-invalid") === "true");
    check(get("message").textContent === "Enter a workspace name.");
    get("cancel").click();
    check(focused("new-workspace") && !get("location").hidden && !get("name").value && get("message").hidden);
    get("workspaces").value = "new";
    get("workspaces").dispatchEvent(new Event("change"));
    get("name").value = "Discard";
    check(!key("Escape", { isComposing: true }) && focused("name"));
    check(key("Escape") && focused("workspaces") && get("creator").hidden && !get("name").value);
    get("new-workspace").click();
    get("name").value = "Synthetic";
    get("creator").requestSubmit();
    await wait(() => get("space-name").textContent === "Synthetic");
    check(get("creator").hidden && focused("address") && get("spaces").children.length === 3);
    get("add").click();
    await wait(() => get("tabs").childElementCount === 2);
    check(focused("address") && !key("Home") && !key("ArrowLeft"));
    check(name(pick(0)) === "New tab · Tab 1 of 2" && name(pick(1)) === "New tab · Tab 2 of 2");
    check(!key("Tab", { ctrlKey: true, repeat: true }) && !key("Tab", { metaKey: true }));
    await select(0, "Tab", { ctrlKey: true });
    await select(1, "Tab", { ctrlKey: true, shiftKey: true });
    await select(0, "Home");
    await select(1, "End");
    check(!key("ArrowLeft", { altKey: true }) && !key("l", { ctrlKey: true, metaKey: true }));
    get("language").click();
    await wait(() => document.documentElement.lang === "it" && get("tabs").textContent.includes("Nuova scheda"));
    check(name(get("tabs")) === "Schede" && name(pick(1)) === "Nuova scheda · Scheda 2 di 2");
    check(document.activeElement === pick(1) && get("space-name").textContent === "Synthetic");
    check(name(get("name")) === "Nome dell’area di lavoro" && name(get("cancel")) === "Annulla");
    errorView("conflict", "Impossibile annullare l’importazione", "Cronologia importazioni");
    errorView("stale", "Anteprima da aggiornare", "Scegli file…");
    errorView("staleUndo", "Aggiorna la cronologia", "Cronologia importazioni");
    errorView("recovery", "Importazione non disponibile", "Cronologia importazioni");
    errorView("private", "Importazione non disponibile", "Scegli file…");
    check(name(get("import-history")) === "Cronologia importazioni");
    window.renderImport({ kind: "preview", token: "synthetic", duplicate: false,
        summary: { has_favorites: false, has_session: true, windows: 1, tabs: 1, pinned: 0, groups: 0,
            labeled: 1, ambiguous: 0 } });
    check(get("favorites-counts").textContent === "Nessun file selezionato");
    check(get("session-counts").textContent === "1 finestra · 1 scheda · 0 schede fissate · 0 gruppi");
    check(!get("import-action").disabled);
    window.renderImport(null);

    // Simulate a lazy restore in the toolbar only. Never submit the fixture or change the book.
    const original = state;
    const secondWindow = { ...original, profile: 2, windowId: 12, windows: desk.windows, persistence: "applied",
        favoriteEnabled: true, canMoveTab: true, canMoveWorkspace: true };
    window.render(secondWindow);
    window.renderFavorites(favorites);
    check(get("favorites-title").textContent === "Preferiti" && get("favorites-profile").textContent === "Profilo 2");
    check(list.querySelector(".favorite-open").textContent === "Apri in nuova scheda");
    list.querySelector(".favorite-remove").click();
    check(get("favorite-confirm").textContent === "Elimina" && get("favorites-close").textContent === "Annulla");
    window.renderFavorites({ ...favorites, error: "stale" });
    check(get("favorite-status").textContent.includes("Aggiorna") && get("favorite-refresh").textContent === "Aggiorna");
    window.renderFavorites(null);
    get("windows").click();
    check(focused("window-focus") && name(get("window-profile")) === "Apri profilo 1");
    check(get("window-focus").options[1].textContent === "Finestra 7 · Attiva");
    check(!get("window-move").disabled && get("window-move").options[1].value === "7");
    check(!get("window-workspace").disabled && get("window-workspace").options[1].value === "7");
    window.render({ ...secondWindow, live: true });
    check(get("window-move").disabled && get("window-workspace").disabled);
    window.render({ ...secondWindow, tabs: original.tabs.map(t => ({ ...t, group: 4 })) });
    check(!get("window-move").disabled);
    window.render({ ...secondWindow, canMoveWorkspace: false });
    check(get("window-workspace").disabled && !get("window-move").disabled);
    window.render(original);
    check(get("windows").hidden && get("window-actions").hidden);
    const saved = "https://example.test/saved";
    const restored = { ...original, tabs: original.tabs.map(tab => ({ ...tab, address: saved })) };
    window.render(restored);
    check(get("address").value === saved && get("url").value === saved);
    check(key("l", primary) && focused("url") && get("url").selectionStart === 0
        && get("url").selectionEnd === saved.length);
    for (const [field, submit] of [["url", "go"], ["address", "visit"]]) {
        get(field).focus();
        get(field).value = "draft.test";
        get(field).dispatchEvent(new Event("input"));
        window.render(restored);
        check(get(field).value === "draft.test" && name(get(submit)) === "Vai all'indirizzo");
        check(key("Escape") && focused(field) && get(field).value === saved);
        check(name(get(submit)) === "Apri pagina salvata" && name(get(field)).includes("Indirizzo salvato"));
        check(!name(get(field)).includes(saved));
    }
    check(name(get("url")) !== name(get("address")));
    window.render(original);
    check(!get("url").value && !get("address").value && !document.querySelector("main").hidden);

    // Exercise two distinct occurrences of one address without touching the native book.
    const projection = { ...original,
        groups: [{ id: 700, name: "Research", color: "blue", collapsed: false }],
        tabs: original.tabs.map((tab, index) => ({ ...tab, address: saved,
            pinned: index === 0, group: index === 0 ? null : 700, title: "First projection" })) };
    window.render(projection);
    const firstOccurrence = get(`tab-${projection.tabs[0].id}`);
    const secondOccurrence = get(`tab-${projection.tabs[1].id}`);
    const firstPin = firstOccurrence.querySelector("svg");
    const activeActions = get(`actions-${projection.active}`);
    const activeClose = get(`close-${projection.active}`);
    secondOccurrence.focus();
    const renamed = { ...projection, tabs: [projection.tabs[0], { ...projection.tabs[1], title: "New title" }] };
    window.render(renamed);
    check(get(firstOccurrence.id) === firstOccurrence && get(secondOccurrence.id) === secondOccurrence);
    check(firstOccurrence.querySelector("svg") === firstPin && name(firstOccurrence) === "First projection · Scheda 1 di 2 · Fissata");
    check(document.activeElement === secondOccurrence && secondOccurrence.getAttribute("aria-pressed") === "true");
    check(name(secondOccurrence) === "New title · Scheda 2 di 2 · Research");
    check(name(activeActions).includes(name(secondOccurrence)) && name(activeClose).includes(name(secondOccurrence)));
    activeActions.click();
    check(get("target").textContent === "Scheda 2 di 2 · New title");
    const retitled = { ...renamed, tabs: [{ ...renamed.tabs[0], title: "Pinned title" },
        { ...renamed.tabs[1], title: "Latest title" }] };
    window.render(retitled);
    check(name(firstOccurrence).includes("Pinned title · Scheda 1 di 2") && firstOccurrence.querySelector("svg") === firstPin);
    check(!get("tab-actions").hidden && get("target").textContent === "Scheda 2 di 2 · Latest title");
    check(name(get("tab-actions")).includes("Latest title") && key("Escape"));
    window.render({ ...retitled, language: "en", labels: regular.labels });
    check(get(secondOccurrence.id) !== secondOccurrence);
    check(name(get(secondOccurrence.id)) === "Latest title · Tab 2 of 2 · Research");
    window.render(original);

    // A third tab distinguishes forward from backward and tests focus after closing.
    check(key("t", primary));
    await wait(() => get("tabs").childElementCount === 3);
    check(focused("address"));
    await select(0, "Tab", { ctrlKey: true });
    await select(2, "Tab", { ctrlKey: true, shiftKey: true });
    await select(0, "ArrowRight");
    await select(2, "ArrowLeft");
    check(key("w", primary));
    await wait(() => get("tabs").childElementCount === 2);
    check(document.activeElement === pick(1) && pick(1).getAttribute("aria-pressed") === "true");

    const choose = (id, value) => {
        get(id).value = String(value);
        get(id).dispatchEvent(new Event("change"));
    };
    const submit = (value, color) => {
        check(focused("name"));
        get("name").value = value;
        if (color) get("colors").querySelector('[value="' + color + '"]').click();
        get("creator").requestSubmit();
    };
    const actions = () => document.querySelector(".active .actions").click();
    const study = state.space;
    const first = state.tabs[0].id;
    const second = state.active;
    choose("workspaces", "new");
    submit("Temporary");
    await wait(() => state.spaces.length === 3);
    const temporary = state.space;
    choose("workspaces", "rename");
    check(get("name").value === "Temporary");
    submit("Review");
    await wait(() => get("space-name").textContent === "Review");
    check(state.space === temporary);
    actions();
    get("new-group").click();
    submit("Only", "yellow");
    await wait(() => state.groups.length === 1);
    check(document.querySelector(".toggle").disabled);
    choose("workspaces", "delete");
    check(focused("cancel") && get("delete-name").textContent === "Review");
    check(get("cancel").getAttribute("aria-describedby") === "delete-name delete-help");
    check(key("Escape") && focused("workspaces") && state.space === temporary);
    choose("workspaces", "delete");
    get("confirm").click();
    await wait(() => state.spaces.length === 2 && state.space === study);
    check(state.active === second && state.groups.length === 0);

    pick(1).focus();
    check(key("F10", { shiftKey: true }) && focused("pin"));
    check(get("move-right").disabled && name(get("move-left")) === "Sposta scheda a sinistra");
    get("move-left").click();
    await wait(() => state.tabs[0].id === second);
    check(state.active === second && document.activeElement === pick(0));
    actions();
    get("move-right").click();
    await wait(() => state.tabs[0].id === first);
    actions();
    get("pin").click();
    await wait(() => state.tabs[0].pinned);
    check(state.tabs[0].id === second && name(pick(0)).includes("Fissata"));
    actions();
    check(get("new-group").hidden && get("move-right").disabled);
    get("pin").click();
    await wait(() => !state.tabs[0].pinned);
    actions();
    get("pin").click();
    await wait(() => state.tabs[0].pinned);
    pick(1).click();
    await wait(() => state.active === first);
    actions();
    get("new-group").click();
    check(get("colors").children.length === 7);
    submit("   ");
    check(get("message").textContent === "Inserisci un nome per il gruppo.");
    submit("Notes", "blue");
    await wait(() => state.groups.length === 1);
    const group = state.groups[0].id;
    check(state.groups[0].color === "blue" && state.tabs[1].group === group);
    get("edit-" + group).click();
    check(get("name").value === "Notes");
    submit("Research", "green");
    await wait(() => state.groups[0].color === "green");
    check(state.groups[0].id === group && get("group-" + group).textContent === "Research");
    get("add").click();
    await wait(() => state.tabs.length === 3);
    const last = state.active;
    actions();
    check(get("assign").value === "" && !get("assign").hidden);
    choose("assign", group);
    await wait(() => state.tabs[2].group === group);
    actions();
    check(get("pin").disabled && focused("ungroup"));
    get("ungroup").click();
    await wait(() => state.tabs[2].group === null);
    get("group-" + group).click();
    await wait(() => state.groups[0].collapsed);
    check(!get("tab-" + first) && get("group-" + group).getAttribute("aria-expanded") === "false");
    check(key("Tab", { ctrlKey: true }));
    await wait(() => state.active === second);
    check(key("ArrowRight"));
    await wait(() => state.active === last);
    get("group-" + group).click();
    await wait(() => !state.groups[0].collapsed);
    get("tab-" + first).click();
    await wait(() => state.active === first);
    get("group-" + group).click();
    await wait(() => state.groups[0].collapsed && state.active === last);
    check(focused("tab-" + last));

    get("options").click();
    check(get("preview").offsetWidth > 0 && get("preview").textContent === "Anteprima importazione…");
    check(get("compact").textContent === "Schede compatte" && !state.compact);
    get("compact").click();
    await wait(() => get("compact").getAttribute("aria-checked") === "true");
    check(get("tabs").classList.contains("compact") && key("Escape"));
    actions();
    check(!get("move-left").disabled && get("move-right").disabled && key("Escape"));
    choose("workspaces", state.spaces[0].id);
    await wait(() => state.space !== study);
    check(state.tabs.length === 1 && state.groups.length === 0);
    choose("workspaces", study);
    await wait(() => state.space === study);
    check(state.active === last && state.groups[0].collapsed && state.tabs[0].pinned && state.compact);
    get("save").click();
    await wait(() => get("message").textContent === "Aree di lavoro salvate");
    window.ipc.postMessage("verified");
})().catch(() => window.ipc.postMessage("toolbar-check-failed"));
