// Injected only into a disposable regular profile after the first fixture load.
let desktopAssertion = 0;
(async () => {
    const get = id => document.getElementById(id);
    const dialog = get("favorites-dialog");
    const list = get("favorite-list");
    const macOS = navigator.platform.startsWith("Mac");
    const primary = macOS ? { metaKey: true } : { ctrlKey: true };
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
    const switchLanguage = async (id, locale) => {
        if (state.language !== locale) get("language").click();
        await wait(id, () => state.language === locale && document.documentElement.lang === locale);
    };
    stage("favorites");
    await wait(1, () => state?.tabs.length === 2 && state.canBookmark && loaded());
    const language = state.language;
    const otherLanguage = language === "it" ? "en" : "it";
    const original = state.active;
    const url = state.tabs.at(-1).address;
    key(2, "d", primary);
    await wait(3, () => ready() && list.childElementCount === 1);
    check(4, () => list.querySelector("bdi").textContent === "Synthetic favorite");
    check(5, () => list.querySelector('bdi[dir="ltr"]').textContent === url && state.tabs.length === 2);
    list.querySelector(".favorite-open").click();
    await wait(6, () => !dialog.open && state.tabs.length === 3 && loaded());
    check(7, () => /^http:\/\/127\.0\.0\.1:\d+\/favorite$/.test(url)
        && new Set(state.tabs.map(tab => tab.id)).size === 3
        && state.tabs[1].id === original && state.tabs.at(-1).address === url);
    key(8, "O", { ...primary, shiftKey: true });
    await wait(9, () => ready() && list.childElementCount === 1);
    list.querySelector(".favorite-rename").click();
    // Let the toolbar settle after a native focus change. The same deadline
    // and exact focus assertions apply to both visible fixture variants.
    await wait(10, () => document.activeElement === get("favorite-title"));
    get("favorite-title").value = "Renamed favorite";
    get("favorite-save").click();
    await wait(11, () => ready() && list.querySelector("bdi")?.textContent === "Renamed favorite");

    const favoriteCopy = {
        en: {
            title: "Favorites", open: "Open in new tab", rename: "Rename favorite",
            remove: "Delete favorite", question: "Delete this favorite?", confirm: "Delete",
            cancel: "Cancel", empty: "No favorites yet.",
        },
        it: {
            title: "Preferiti", open: "Apri in nuova scheda", rename: "Rinomina preferito",
            remove: "Elimina preferito", question: "Eliminare questo preferito?", confirm: "Elimina",
            cancel: "Annulla", empty: "Nessun preferito.",
        },
    };
    const verifyFavorite = (id, copy) => check(id, () => ready() && state.profile === 2
        && get("favorites-title").textContent === copy.title
        && list.childElementCount === 1 && !list.hidden
        && list.querySelector("bdi")?.textContent === "Renamed favorite"
        && list.querySelector('bdi[dir="ltr"]')?.textContent === url
        && list.querySelector(".favorite-open")?.textContent === copy.open
        && list.querySelector(".favorite-rename")?.getAttribute("aria-label") === copy.rename
        && list.querySelector(".favorite-remove")?.getAttribute("aria-label") === copy.remove);
    const confirmFavorite = async (id, copy) => {
        list.querySelector(".favorite-remove").click();
        await wait(id, () => document.activeElement === get("favorites-close") && !get("favorite-confirm").hidden);
        check(id, () => get("favorites-title").textContent === copy.question
            && get("favorite-confirm").textContent === copy.confirm
            && get("favorites-close").textContent === copy.cancel);
    };
    // Reopen via the native favorite list after each switch while the saved row exists.
    for (const locale of [language, otherLanguage]) {
        const copy = favoriteCopy[locale];
        verifyFavorite(58, copy);
        await confirmFavorite(12, copy);
        get("favorites-close").click();
        verifyFavorite(59, copy);
        key(60, "Escape");
        await wait(61, () => !dialog.open);
        await switchLanguage(62, locale === language ? otherLanguage : language);
        key(63, "O", { ...primary, shiftKey: true });
        await wait(64, ready);
    }
    verifyFavorite(65, favoriteCopy[language]);
    await confirmFavorite(12, favoriteCopy[language]);
    get("favorite-confirm").click();
    await wait(13, () => ready() && !list.childElementCount && !get("favorites-empty").hidden);
    check(66, () => get("favorites-empty").textContent === favoriteCopy[language].empty);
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
    const [blank, first, second] = state.tabs.map(tab => tab.id);
    const selected = id => state.active === id
        && document.querySelector("#tabs .choose[aria-pressed='true']")?.id === "tab-" + id;
    const shown = ids => [...document.querySelectorAll("#tabs .choose")].map(tab => tab.id).join(",")
        === ids.map(id => "tab-" + id).join(",");
    const samePages = () => state.tabs.length === 3 && state.tabs[0].id === blank
        && state.tabs.slice(1).every(tab => tab.address === url);
    const issued = new Set([blank, first, second]);
    const checkTabs = async locale => {
        const italian = locale === "it";
        const add = get("add");
        check(85, () => state.regular && state.profile === 2
            && add.getAttribute("aria-label") === (italian ? "Apri una nuova scheda" : "Open a new tab"));
        add.click();
        await wait(86, () => state.tabs.length === 4 && !state.live && !issued.has(state.active));
        const created = state.active;
        issued.add(created);
        const order = ids => tabIds() === ids.join(",") && shown(ids)
            && state.tabs.filter(item => item.id === first || item.id === second)
                .every(item => item.address === url && item.group === null)
            && state.tabs.find(item => item.id === created)?.address === null;
        check(86, () => order([blank, first, second, created]) && selected(created));
        get("tab-" + first).click();
        await wait(87, () => state.live && selected(first) && order([blank, first, second, created]));
        get("tab-" + created).click();
        await wait(88, () => !state.live && selected(created));

        get("actions-" + created).click();
        const left = get("move-left");
        check(89, () => !left.disabled
            && left.getAttribute("aria-label") === (italian ? "Sposta scheda a sinistra" : "Move tab left"));
        left.click();
        await wait(89, () => order([blank, first, created, second]) && selected(created) && !state.live);
        get("actions-" + created).click();
        const right = get("move-right");
        check(90, () => !right.disabled
            && right.getAttribute("aria-label") === (italian ? "Sposta scheda a destra" : "Move tab right"));
        right.click();
        await wait(90, () => order([blank, first, second, created]) && selected(created) && !state.live);

        get("close-" + created).click();
        await wait(91, () => tabIds() === before && selected(active) && loaded() && samePages());
    };
    const checkGroup = async locale => {
        const italian = locale === "it";
        const name = "Fixture pages";
        const color = italian ? "Verde" : "Green";
        const toggleLabel = collapsed => (collapsed
            ? (italian ? "Espandi gruppo" : "Expand group")
            : (italian ? "Comprimi gruppo" : "Collapse group")) + " · " + name + " · " + color;
        const actions = id => get("actions-" + id).click();

        get("tab-" + first).click();
        await wait(67, () => selected(first) && state.live);
        actions(first);
        check(68, () => !get("tab-actions").hidden && !get("new-group").hidden
            && get("new-group").textContent === (italian ? "Nuovo gruppo" : "New group"));
        get("new-group").click();
        get("name").value = name;
        get("colors").querySelector('[value="green"]').checked = true;
        get("creator").requestSubmit();
        await wait(69, () => state.groups.length === 1);
        const group = state.groups[0].id;
        const toggle = () => get("group-" + group);
        const grouped = (order, collapsed, selection) => {
            const [head] = state.groups;
            return state.groups.length === 1 && head.id === group && head.name === name
                && head.color === "green" && head.collapsed === collapsed
                && samePages() && state.tabs[0].group === null
                && state.tabs.slice(1).every(tab => tab.group === group)
                && tabIds() === [blank, ...order].join(",")
                && shown(collapsed ? [blank] : [blank, ...order]) && selected(selection)
                && toggle()?.textContent === name && toggle().getAttribute("aria-expanded") === String(!collapsed)
                && toggle().getAttribute("aria-label") === toggleLabel(collapsed);
        };
        check(70, () => tabIds() === before && selected(first) && state.tabs[1].group === group
            && state.tabs[2].group === null && toggle()?.getAttribute("aria-label") === toggleLabel(false));
        get("tab-" + second).click();
        await wait(71, () => selected(second) && loaded());
        actions(second);
        const assign = get("assign");
        check(72, () => !assign.hidden && assign.getAttribute("aria-label") === (italian ? "Aggiungi al gruppo" : "Add to group")
            && [...assign.options].some(option => option.value === String(group) && option.textContent === name + " · " + color));
        assign.value = String(group);
        assign.dispatchEvent(new Event("change", { bubbles: true }));
        await wait(73, () => grouped([first, second], false, second) && loaded());

        actions(second);
        check(74, () => get("pin").disabled && !get("move-left").disabled);
        get("move-left").click();
        await wait(75, () => grouped([second, first], false, second) && state.live);
        actions(second);
        check(76, () => get("move-left").disabled && !get("move-right").disabled);
        get("move-right").click();
        await wait(77, () => grouped([first, second], false, second) && loaded());

        toggle().click();
        await wait(78, () => grouped([first, second], true, blank) && !state.live);
        toggle().click();
        await wait(79, () => grouped([first, second], false, blank) && !state.live);
        get("tab-" + first).click();
        await wait(80, () => grouped([first, second], false, first) && state.live);

        actions(first);
        check(81, () => !get("ungroup").hidden
            && get("ungroup").textContent === (italian ? "Rimuovi dal gruppo" : "Remove from group"));
        get("ungroup").click();
        await wait(82, () => tabIds() === before && selected(first) && state.tabs[1].group === null
            && state.tabs[2].group === group);
        get("tab-" + second).click();
        await wait(83, () => selected(second) && loaded());
        actions(second);
        get("ungroup").click();
        await wait(84, () => state.groups.length === 0 && state.tabs.every(tab => tab.group === null)
            && !toggle() && tabIds() === before && shown([blank, first, second]) && selected(active) && loaded());
    };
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
    for (const locale of [language, otherLanguage]) {
        stage("settings");
        await switchLanguage(30, locale);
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
        if (macOS) {
            // The desktop fixture acquires the loaded input's AppKit focus
            // and sends the real chord followed by one native repeat.
            window.ipc.postMessage("focus-reopen");
        } else {
            key(55, "T", { ...primary, shiftKey: true });
        }
        await wait(56, () => state.active !== copyId && lazyCopy());
        get("close-" + state.active).click();
        await wait(57, () => tabIds() === before && state.active === active && loaded());

        await checkGroup(locale);
        stage("tabs");
        await checkTabs(locale);
    }
    await switchLanguage(45, language);
    check(46, () => before === tabIds() && state.active === active && loaded());
    window.ipc.postMessage("desktop-ok");
})().catch(() => window.ipc.postMessage("desktop-error:" + desktopAssertion));
