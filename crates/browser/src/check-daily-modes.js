// Runs only in the native disposable daily-mode fixture.
let dailyModeStage = "managed-en";
(async () => {
    const get = id => document.getElementById(id);
    const daily = get("daily-settings-dialog");
    const check = (condition) => {
        if (!condition) throw new Error("Daily mode mismatch");
    };
    const deadline = performance.now() + 15000;
    const wait = async condition => {
        while (!condition()) {
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const open = () => {
        get("url").value = "rustriva://settings";
        get("location").requestSubmit();
    };

    await wait(() => state && state.language === "en");
    const isPrivate = state.private;
    const ids = state.tabs.map(tab => tab.id).join(",");
    const active = state.active;
    for (const locale of ["en", "it"]) {
        dailyModeStage = (isPrivate ? "private-" : "managed-") + locale;
        if (state.language !== locale) {
            get("language").click();
            await wait(() => state.language === locale);
        }
        check(get("daily-setup").hidden && !state.canBookmark && !state.importsEnabled);
        if (isPrivate) {
            check(!state.regular && state.daily === null && get("daily-settings").hidden);
            open();
            const denied = locale === "it" ? "Le impostazioni non sono disponibili in questa finestra."
                : "Settings are unavailable in this window.";
            await wait(() => !get("message").hidden && get("message").textContent === denied);
            check(!daily.open);
        } else {
            check(state.regular && state.managed && state.daily.onboardingAvailable === false);
            open();
            await wait(() => daily.open && document.activeElement === get("daily-settings-title"));
            const title = locale === "it" ? "Impostazioni" : "Settings";
            check(get("daily-settings-title").textContent === title);
            for (const [field, value] of Object.entries({
                startup: "restore", zoom: "125", contrast: "true", search: "off", density: "compact",
            })) {
                const control = get("daily-" + field);
                check(control.disabled && control.value === value);
            }
            check(["default", "import", "import-history", "text-save", "favorites"].every(
                field => get("daily-" + field).disabled
            ));

            // Exercise the trusted host policy independently of the disabled selector.
            send("daily", { operation: "set", key: "startup", value: "new-tab" });
            const denied = locale === "it" ? "I criteri del dispositivo bloccano questa azione."
                : "Device policy blocks this action.";
            await wait(() => get("daily-settings-status").textContent === denied);
            check(state.daily.startup === "restore" && get("daily-startup").value === "restore");
            get("daily-settings-close").click();
            await wait(() => !daily.open);
        }
        check(!state.live && state.active === active && state.tabs.map(tab => tab.id).join(",") === ids);
    }
    get("language").click();
    await wait(() => state.language === "en");
    window.ipc.postMessage("daily-modes-ok");
})().catch(() => window.ipc.postMessage("daily-modes-error:" + dailyModeStage));
