(async expected => {
    "use strict";

    const get = id => document.getElementById(id);
    const post = message => window.ipc.postMessage(message);
    const setup = get("daily-setup");
    const dialog = get("daily-settings-dialog");
    const locale = expected.book.language;
    const copy = locale === "it" ? {
        setup: "Configura Rustriva", choose: "Scegli le impostazioni", later: "Non ora",
        settings: "Impostazioni", restore: "Ripristina la sessione", newTab: "Apri una nuova scheda",
        resume: "Apri pagina salvata", blank: "Nuova scheda",
    } : {
        setup: "Set up Rustriva", choose: "Choose settings", later: "Not now",
        settings: "Settings", restore: "Restore session", newTab: "Open a new tab",
        resume: "Open saved page", blank: "New tab",
    };
    const rendered = node => node.getClientRects().length > 0 && !node.disabled;
    const equal = (actual, value) => JSON.stringify(actual) === JSON.stringify(value);
    const assert = condition => { if (!condition) throw new Error(); };
    const wait = predicate => new Promise((resolve, reject) => {
        const observer = new MutationObserver(check);
        function settle(finish) {
            observer.disconnect();
            clearTimeout(timeout);
            finish();
        }
        function check() {
            if (predicate()) settle(resolve);
        }
        const timeout = setTimeout(() => settle(reject), 10_000);
        observer.observe(document.documentElement, {
            attributes: true, childList: true, characterData: true, subtree: true,
        });
        check();
    });
    const dailyDefaults = startup => state.daily?.regular && state.daily.onboardingAvailable
        && state.daily.startup === startup && state.daily.search === "off"
        && state.daily.zoom === 100 && !state.daily.contrast && !state.compact
        && state.daily.managed.length === 0;

    let checkpoint = "projection";
    try {
        await wait(() => state?.persistence === "applied");
        if (expected.stage === "first-run") {
            checkpoint = "welcome";
            if (locale === "it") {
                assert(state.language === "en" && rendered(get("language")));
                get("language").click();
                await wait(() => document.documentElement.lang === "it");
            }
            assert(dailyDefaults("restore") && !state.daily.completed && !state.live
                && !dialog.open && rendered(setup) && rendered(get("daily-setup-open"))
                && rendered(get("daily-setup-dismiss"))
                && get("daily-setup-title").textContent === copy.setup
                && get("daily-setup-open").textContent === copy.choose
                && get("daily-setup-dismiss").textContent === copy.later);
            checkpoint = "dismiss";
            get("daily-setup-dismiss").click();
            await wait(() => state.daily.completed && setup.hidden);
        }

        checkpoint = "projection";
        const book = expected.book;
        const layout = book.layouts[book.active];
        const selected = layout.tabs[layout.selected];
        const savedAddress = selected.address ?? "";
        const newTab = ["new-tab", "reopen-new-tab"].includes(expected.stage);
        const hiddenGroups = new Set(layout.groups.filter(group => group.collapsed).map(group => group.id));
        const visibleTabs = layout.tabs.filter(tab => !hiddenGroups.has(tab.group));
        const tabData = ({id, address, pinned, group}) => [id, address, pinned, group];
        assert(state.profile === 1 && state.regular && state.windowId === expected.id
            && state.persistence === "applied" && !state.live && !document.querySelector("main").hidden
            && document.documentElement.lang === locale && dailyDefaults(newTab ? "new-tab" : "restore")
            && state.daily.completed && setup.hidden && !document.querySelector("dialog[open]")
            && state.space === layout.id && state.active === selected.id
            && equal(state.windows, expected.windows)
            && equal(state.spaces.map(item => [item.id, item.name]), book.layouts.map(item => [item.id, item.name]))
            && get("workspaces").value === String(layout.id) && get("space-name").textContent === layout.name
            && equal(state.tabs.map(tabData), layout.tabs.map(tabData)) && equal(state.groups, layout.groups)
            && equal([...document.querySelectorAll("#tabs .choose")].map(tab => tab.id),
                visibleTabs.map(tab => `tab-${tab.id}`))
            && equal([...document.querySelectorAll("#tabs .pinned .choose")].map(tab => tab.id),
                visibleTabs.filter(tab => tab.pinned).map(tab => `tab-${tab.id}`))
            && document.querySelector("#tabs .active .choose")?.id === `tab-${selected.id}`
            && layout.groups.every(group => {
                const button = get(`group-${group.id}`);
                return button?.getAttribute("aria-expanded") === String(!group.collapsed)
                    && button.textContent === group.name && button.closest(".group").dataset.color === group.color;
            })
            && get("address").value === savedAddress && get("url").value === savedAddress
            && (savedAddress ? get("visit").getAttribute("aria-label") === copy.resume
                : get(`tab-${selected.id}`).textContent === copy.blank));

        if (expected.stage === "restore" && expected.windows.find(window => window.active)?.id === expected.id) {
            window.selectStartupForCheck = async () => {
                let checkpoint = "settings";
                try {
                    const settings = get("daily-settings");
                    get("options").click();
                    assert(rendered(settings) && settings.textContent === copy.settings);
                    settings.click();
                    await wait(() => dialog.open);
                    const control = get("daily-startup");
                    assert(get("daily-settings-title").textContent === copy.settings
                        && rendered(control) && control.value === "restore"
                        && equal([...control.options].map(option => [option.value, option.textContent]),
                            [["restore", copy.restore], ["new-tab", copy.newTab]]));
                    checkpoint = "selection";
                    control.value = "new-tab";
                    control.dispatchEvent(new Event("change", {bubbles: true}));
                    await wait(() => state.daily.startup === "new-tab" && !get("daily-settings-body").hasAttribute("aria-busy"));
                    assert(control.value === "new-tab" && state.active === selected.id);
                    checkpoint = "close";
                    get("daily-settings-close").click();
                    await wait(() => !dialog.open);
                    post("startup-selected");
                } catch {
                    post(`startup-error:${checkpoint}`);
                }
            };
        }
        post("startup-projected");
    } catch {
        post(`startup-error:${checkpoint}`);
    }
})
