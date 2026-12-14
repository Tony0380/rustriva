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

    // Simulate a lazy restore in the toolbar only. Never submit the fixture or change the book.
    const original = state;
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
    get("save").click();
    await wait(() => get("message").textContent === "Aree di lavoro salvate");

    // A third, unsaved tab distinguishes forward from backward and tests focus after closing.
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
    window.ipc.postMessage("verified");
})();
