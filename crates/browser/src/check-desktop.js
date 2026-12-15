// Injected only into a disposable regular profile after the first fixture load.
let desktopAssertion = 0;
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("favorites-dialog");
    const list = get("favorite-list");
    const primary = navigator.platform.startsWith("Mac") ? { metaKey: true } : { ctrlKey: true };
    const check = (id, condition) => {
        desktopAssertion = id;
        if (!condition()) throw new Error("Desktop check failed.");
    };
    const deadline = performance.now() + 25000;
    const wait = async (id, condition) => {
        desktopAssertion = id;
        while (!condition()) {
            check(id, () => performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const key = (id, key, options = {}) => check(id, () => !document.activeElement.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...options })
    ));
    const ready = () => dialog.open && !get("favorites-close").disabled;
    const loaded = () => state.live && state.tabs.at(-1).id === state.active
        && state.tabs.at(-1).title === "Synthetic favorite";
    const stage = name => window.ipc.postMessage("desktop-step:" + name);
    stage("favorites");
    await wait(1, () => state?.tabs.length === 2 && state.canBookmark && loaded());
    const original = state.active;
    const url = state.tabs.at(-1).address;
    key(2, "d", primary);
    await wait(3, () => ready() && list.childElementCount === 1);
    check(4, () => list.querySelector("bdi").textContent === "Synthetic favorite");
    check(5, () => list.querySelector('bdi[dir="ltr"]').textContent === url && state.tabs.length === 2);
    list.querySelector(".favorite-open").click();
    await wait(6, () => !dialog.open && state.tabs.length === 3 && loaded());
    check(7, () => state.active !== original && state.tabs[1].id === original && state.tabs.at(-1).address === url);
    key(8, "O", { ...primary, shiftKey: true });
    await wait(9, () => ready() && list.childElementCount === 1);
    list.querySelector(".favorite-rename").click();
    // Let the toolbar settle after a native focus change. The same deadline
    // and exact focus assertions apply to both visible fixture variants.
    await wait(10, () => document.activeElement === get("favorite-title"));
    get("favorite-title").value = "Renamed favorite";
    get("favorite-save").click();
    await wait(11, () => ready() && list.querySelector("bdi")?.textContent === "Renamed favorite");
    list.querySelector(".favorite-remove").click();
    await wait(12, () => document.activeElement === get("favorites-close") && !get("favorite-confirm").hidden);
    get("favorite-confirm").click();
    await wait(13, () => ready() && !list.childElementCount && !get("favorites-empty").hidden);
    key(14, "Escape");
    await wait(15, () => !dialog.open);
    check(16, () => state.tabs.length === 3 && loaded());

    stage("about");
    const about = get("updates-dialog");
    const openAbout = () => {
        get("url").value = "rustriva://settings/help";
        get("location").requestSubmit();
    };
    openAbout();
    await wait(17, () => about.open && updatesView?.status === "blocked");
    const version = get("updates-version").textContent;
    check(18, () => /^\d+\.\d+\.\d+$/.test(version) && state.canBookmark);
    check(19, () => state.tabs.length === 3 && state.tabs.at(-1).address === url);
    get("updates-dismiss").click();
    await wait(20, () => !about.open);

    stage("update-fixture");
    window.ipc.postMessage("updates-fixture");
    await wait(21, () => window.updatesFixtureReady === true);
    openAbout();
    await wait(22, () => about.open && updatesView?.status === "available");
    const [major, minor, patch] = version.split(".");
    const nextVersion = `${major}.${minor}.${Number(patch) + 1}`;
    check(23, () => get("updates-version").textContent === version);
    check(24, () => get("updates-detail").textContent.includes(nextVersion));
    get("updates-primary").click();
    await wait(25, () => updatesView?.status === "ready");
    check(26, () => /\.(exe|dmg)$/.test(get("updates-file").textContent));
    check(27, () => get("updates-version").textContent === version);
    get("updates-dismiss").click();
    await wait(28, () => !about.open);
    check(29, () => state.tabs.length === 3 && loaded());

    stage("settings");
    const daily = get("daily-settings-dialog");
    const tabIds = () => state.tabs.map(tab => tab.id).join(",");
    const before = tabIds();
    const active = state.active;
    const openDaily = () => {
        get("url").value = "rustriva://settings";
        get("location").requestSubmit();
    };
    const choose = async (assertion, id, value, confirmed) => {
        const field = get(id);
        check(assertion, () => !field.disabled);
        field.value = value;
        field.dispatchEvent(new Event("change", { bubbles: true }));
        await wait(assertion, () => confirmed() && !get("daily-settings-body").hasAttribute("aria-busy"));
    };
    const language = state.language;
    for (const locale of [language, language === "it" ? "en" : "it"]) {
        if (state.language !== locale) {
            raw("language");
            await wait(30, () => state.language === locale);
        }
        openDaily();
        await wait(31, () => daily.open && document.activeElement === get("daily-settings-title"));
        check(32, () => get("daily-settings-title").textContent === (locale === "it" ? "Impostazioni" : "Settings"));
        check(33, () => get("daily-default").disabled && state.daily.startup === "restore");
        await choose(34, "daily-startup", "new-tab", () => state.daily.startup === "new-tab");
        await choose(35, "daily-startup", "restore", () => state.daily.startup === "restore");
        await choose(36, "daily-zoom", "125", () => state.daily.zoom === 125);
        await choose(37, "daily-zoom", "100", () => state.daily.zoom === 100);
        await choose(38, "daily-contrast", "true", () => document.documentElement.hasAttribute("data-daily-contrast"));
        await choose(39, "daily-contrast", "false", () => !document.documentElement.hasAttribute("data-daily-contrast"));
        await choose(40, "daily-search", "duckduckgo", () => state.daily.search === "duckduckgo");
        await choose(41, "daily-search", "off", () => state.daily.search === "off");
        check(42, () => before === tabIds() && state.active === active);
        get("daily-settings-close").click();
        await wait(43, () => !daily.open);
        await wait(44, () => document.activeElement === get("url"));

        const options = get("options");
        const settings = get("daily-settings");
        const settingsTitle = locale === "it" ? "Impostazioni" : "Settings";
        options.click();
        check(47, () => options.getAttribute("aria-expanded") === "true"
            && !get("settings").hidden && !settings.hidden && !settings.disabled
            && settings.textContent === settingsTitle);
        settings.click();
        await wait(48, () => daily.open && document.activeElement === get("daily-settings-title"));
        check(49, () => get("daily-settings-title").textContent === settingsTitle);
        get("daily-settings-close").click();
        await wait(50, () => !daily.open && document.activeElement === options
            && options.getAttribute("aria-expanded") === "false");

        const lazyCopy = () => !state.live && state.active !== active
            && state.tabs.slice(0, -1).map(tab => tab.id).join(",") === before
            && state.tabs.at(-1).id === state.active && state.tabs.at(-1).address === url;
        const duplicate = get("daily-tab-duplicate");
        get("actions-" + active).click();
        check(51, () => !get("tab-actions").hidden && !duplicate.hidden && !duplicate.disabled
            && duplicate.textContent === (locale === "it" ? "Duplica scheda" : "Duplicate tab"));
        duplicate.click();
        await wait(52, lazyCopy);
        const copyId = state.active;
        get("close-" + copyId).click();
        await wait(53, () => tabIds() === before && state.active === active && loaded() && state.canReopenTab);
        const reopen = get("daily-tab-reopen");
        get("actions-" + active).click();
        check(54, () => !get("tab-actions").hidden && !reopen.hidden && !reopen.disabled
            && reopen.textContent === (locale === "it" ? "Riapri scheda chiusa" : "Reopen closed tab"));
        key(55, "T", { ...primary, shiftKey: true });
        await wait(56, () => state.active !== copyId && lazyCopy());
        get("close-" + state.active).click();
        await wait(57, () => tabIds() === before && state.active === active && loaded());
    }
    raw("language");
    await wait(45, () => state.language === language);
    check(46, () => before === tabIds() && state.active === active && loaded());
    window.ipc.postMessage("desktop-ok");
})().catch(() => window.ipc.postMessage("desktop-error:" + desktopAssertion));
