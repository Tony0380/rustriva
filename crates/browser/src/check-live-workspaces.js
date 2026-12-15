// Injected only into the two trusted toolbars of the disposable native fixture.
(port => {
    const get = id => document.getElementById(id);
    const origin = `http://127.0.0.1:${port}`;
    const a = { space: 1, tab: 2, path: "/workspace-a", title: "Synthetic workspace A" };
    const b = { space: 4, tab: 5, path: "/workspace-b", title: "Synthetic workspace B" };
    const c = { space: 8, tab: 9, path: "/workspace-c", title: "Synthetic workspace C" };
    const strings = {
        en: {
            focus: "Switch window",
            tab: "Move tab to… Choose an unloaded tab and leave at least one visible tab here.",
            space: "Move workspace to… Leave another workspace here and choose a workspace with no loaded pages.",
            denied: "Couldn’t move. Check the selection and destination.",
        },
        it: {
            focus: "Cambia finestra",
            tab: "Sposta scheda in… Scegli una scheda non caricata e lascia qui almeno una scheda visibile.",
            space: "Sposta area di lavoro in… Lascia qui un’altra area di lavoro e scegli un’area senza pagine caricate.",
            denied: "Spostamento non riuscito. Controlla la selezione e la destinazione.",
        },
    };
    let assertion = 1;
    const deadline = performance.now() + 32000;
    const check = (id, condition) => {
        assertion = id;
        if (!condition) throw new Error("Workspace fixture mismatch");
    };
    const wait = async (id, condition) => {
        assertion = id;
        while (!condition()) {
            check(id, performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const pick = (control, value) => {
        control.value = String(value);
        control.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const activeWindow = id => state.windows.filter(window => window.active && !window.closed)
        .map(window => window.id).join(",") === String(id);
    const selected = id => state.active === id
        && get("tab-" + id)?.getAttribute("aria-pressed") === "true";
    const blank = (page, id = page.tab) => state.space === page.space && selected(id)
        && !state.live && state.tabs.find(tab => tab.id === id)?.address === null;
    const loaded = page => state.space === page.space && selected(page.tab) && state.live
        && state.tabs.length === 2
        && state.tabs[0].id === page.tab && state.tabs[0].address === origin + page.path
        && state.tabs[0].title === page.title && state.tabs[1].id === page.tab + 1
        && state.tabs[1].address === null;

    async function load(page) {
        await wait(2, () => blank(page));
        get("url").value = origin + page.path;
        get("location").requestSubmit();
        await wait(3, () => loaded(page));
    }

    async function chooseArea(page, hasPage = true) {
        const areas = get("workspaces");
        check(4, !areas.disabled && [...areas.options].some(option => option.value === String(page.space)));
        pick(areas, page.space);
        await wait(5, () => areas.value === String(page.space)
            && (hasPage ? loaded(page) : blank(page)));
    }

    async function chooseWindow(id, locale) {
        get("windows").click();
        const control = get("window-focus");
        check(6, !get("window-actions").hidden && !control.disabled
            && control.getAttribute("aria-label") === strings[locale].focus
            && [...control.options].some(option => option.value === String(id)));
        pick(control, id);
        await wait(7, () => activeWindow(id) && get("window-actions").hidden);
    }

    function checkMoveControls(locale, isBlank) {
        get("windows").click();
        const tab = get("window-move");
        const workspace = get("window-workspace");
        const target = control => [...control.options].some(option => option.value === "2");
        check(8, !get("window-actions").hidden && !tab.hidden && !workspace.hidden
            && target(tab) && target(workspace) && tab.disabled !== isBlank && workspace.disabled
            && state.canMoveTab === isBlank && !state.canMoveWorkspace
            && (isBlank || tab.getAttribute("aria-label") === strings[locale].tab)
            && workspace.getAttribute("aria-label") === strings[locale].space);
        get("windows").click();
    }

    async function deny(command, locale, stillSelected) {
        const original = window.notice;
        let notices = 0;
        window.notice = code => {
            if (code === "moveError") notices += 1;
            original(code);
        };
        try {
            raw(command);
            const message = get("message");
            await wait(9, () => notices === 1 && !message.hidden && message.dataset.code === "moveError"
                && message.textContent === strings[locale].denied);
            check(10, stillSelected() && activeWindow(1));
        } finally {
            window.notice = original;
        }
    }

    async function setLanguage(locale, id) {
        if (state.language !== locale) get("language").click();
        await wait(11, () => state.language === locale && document.documentElement.lang === locale
            && activeWindow(id));
    }

    async function exerciseFirst(locale) {
        await setLanguage(locale, 1);
        await chooseArea(b);
        await chooseArea(a);
        checkMoveControls(locale, false);
        await deny("window-move:2", locale, () => loaded(a));
        await deny("window-workspace:2", locale, () => loaded(a));
        get("tab-3").click();
        await wait(12, () => blank(a, 3));
        checkMoveControls(locale, true);
        await deny("window-workspace:2", locale, () => blank(a, 3));
        get("tab-2").click();
        await wait(13, () => loaded(a));
        await chooseWindow(2, locale);
        check(14, loaded(a));
    }

    async function run(stage) {
        const firstWindow = stage.endsWith("-first");
        await wait(1, () => state?.regular && state.profile === 1 && state.persistence === "applied"
            && state.windowId === (firstWindow ? 1 : 2) && activeWindow(state.windowId));
        switch (stage) {
            case "load-first":
                await load(a);
                await chooseArea(b, false);
                await load(b);
                await chooseWindow(2, "en");
                break;
            case "load-second":
                await load(c);
                await chooseWindow(1, "en");
                break;
            case "en-first":
            case "it-first":
                await exerciseFirst(stage.slice(0, 2));
                break;
            case "en-second":
            case "it-second": {
                const locale = stage.slice(0, 2);
                await setLanguage(locale, 2);
                check(15, loaded(c));
                await chooseWindow(1, locale);
                check(16, loaded(c));
                break;
            }
            default:
                check(1, false);
        }
        window.ipc.postMessage("live-workspaces-ok");
    }

    window.runLiveWorkspaces = stage => run(stage)
        .catch(() => window.ipc.postMessage(`live-workspaces-error:${assertion}`));
    window.ipc.postMessage("live-workspaces-ready");
})
