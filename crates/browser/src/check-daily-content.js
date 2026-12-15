// Runs in the bundled toolbar with a disposable native content view.
let contentStage = "ready";
(async () => {
    const get = id => document.getElementById(id);
    const daily = get("daily-settings-dialog");
    const field = get("url");
    const deadline = performance.now() + 30000;
    const check = condition => {
        if (!condition) throw new Error("Daily content mismatch");
    };
    const wait = async condition => {
        while (!condition()) {
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const current = () => state?.tabs.find(tab => tab.id === state.active);
    const width = () => Number(/^Daily content ([1-9][0-9]{2,3})$/.exec(current()?.title)?.[1] ?? 0);
    const type = value => {
        field.value = value;
        field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const submit = value => {
        type(value);
        get("location").requestSubmit();
    };
    const set = async (control, value, applied) => {
        submit("rustriva://settings");
        await wait(() => daily.open && document.activeElement === get("daily-settings-title"));
        const element = get("daily-" + control);
        check(!element.disabled);
        element.value = value;
        element.dispatchEvent(new Event("change", { bubbles: true }));
        await wait(() => applied() && !get("daily-settings-body").hasAttribute("aria-busy"));
        get("daily-settings-close").click();
        await wait(() => !daily.open);
    };
    const ink = () => getComputedStyle(document.documentElement).getPropertyValue("--ink").trim();
    const basis = () => getComputedStyle(document.querySelector("#tabs .tab.active")).flexBasis;

    await wait(() => state?.regular && state.live && current()?.address?.endsWith("/daily-content") && width());
    const tab = state.active;
    const tabIds = () => state.tabs.map(entry => entry.id).join(",");
    const ids = tabIds();
    const origin = new URL(current().address).origin;
    for (const [locale, provider, query] of [
        ["en", "duckduckgo", "synthetic café + group & slot=1"],
        ["it", "bing", "traccia sintetica + caffè & lotto=2"],
    ]) {
        contentStage = "baseline";
        if (state.language !== locale) get("language").click();
        await wait(() => state.language === locale && document.documentElement.lang === locale);
        const address = current().address;
        const samePage = () => state.active === tab && state.live && tabIds() === ids && current().address === address;
        const near = (a, b) => Math.abs(a - b) <= 2;
        const baseline = width();
        const normalInk = ink();
        const normalBasis = basis();
        check(samePage() && baseline >= 120 && normalInk && parseFloat(normalBasis) > 164
            && state.daily.zoom === 100 && !state.daily.contrast && !state.compact);

        contentStage = "zoom";
        await set("zoom", "125", () => state.daily.zoom === 125);
        await wait(() => samePage() && width() / baseline >= .77 && width() / baseline <= .83);
        const zoomed = width();
        check(ink() === normalInk && basis() === normalBasis);
        contentStage = "restore";
        await set("zoom", "100", () => state.daily.zoom === 100);
        await wait(() => samePage() && near(width(), baseline));
        window.ipc.postMessage(`daily-content-width:${locale}:${baseline}:${zoomed}:${width()}`);

        contentStage = "contrast";
        await set("contrast", "true", () => state.daily.contrast === true);
        check(samePage() && near(width(), baseline) && ink() !== normalInk && basis() === normalBasis);
        await set("contrast", "false", () => state.daily.contrast === false);
        check(ink() === normalInk);

        contentStage = "density";
        await set("density", "compact", () => state.compact === true);
        check(samePage() && near(width(), baseline) && basis() === "164px" && ink() === normalInk);
        await set("density", "normal", () => state.compact === false);
        check(samePage() && near(width(), baseline) && basis() === normalBasis);

        contentStage = "search-off";
        check(state.daily.search === "off");
        get("message").hidden = true;
        submit("disabled synthetic search " + locale);
        check(samePage() && !get("message").hidden && get("message").dataset.code === "error");

        contentStage = "search-on";
        await set("search", provider, () => state.daily.search === provider);
        type("synthetic text never submitted " + locale);
        check(samePage());
        get("message").hidden = true;
        submit("file:///synthetic search " + locale);
        check(samePage() && !get("message").hidden && get("message").dataset.code === "error");

        contentStage = "search-receipt";
        submit(query);
        const target = origin + "/search/" + provider + "?" + new URLSearchParams({ q: query });
        await wait(() => state.live && current().address === target && width());
        check(state.active === tab && tabIds() === ids);
        await set("search", "off", () => state.daily.search === "off");
        check(current().address === target && state.active === tab && tabIds() === ids);
    }
    window.ipc.postMessage("daily-content-ok");
})().catch(() => window.ipc.postMessage("daily-content-error:" + contentStage));
