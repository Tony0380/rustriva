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
    let observed;
    window.dailyContentSample = value => { observed = value; };
    const sample = async () => {
        observed = undefined;
        window.ipc.postMessage("daily-content-sample");
        await wait(() => observed !== undefined);
        check(Number.isInteger(observed));
        return observed;
    };
    const measure = async (stage, samePage, matches) => {
        for (;;) {
            contentStage = stage + "-read";
            check(samePage());
            const width = await sample();
            contentStage = stage + "-ratio";
            check(samePage());
            if (matches(width)) return width;
            check(performance.now() < deadline);
            await new Promise(resolve => setTimeout(resolve, 30));
        }
    };
    const type = value => {
        field.value = value;
        field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const submit = value => {
        type(value);
        get("location").requestSubmit();
    };
    const set = async (control, value, applied, closingStage) => {
        submit("rustriva://settings");
        await wait(() => daily.open && document.activeElement === get("daily-settings-title"));
        const element = get("daily-" + control);
        check(!element.disabled);
        element.value = value;
        element.dispatchEvent(new Event("change", { bubbles: true }));
        await wait(() => applied() && !get("daily-settings-body").hasAttribute("aria-busy"));
        if (closingStage) contentStage = closingStage;
        get("daily-settings-close").click();
        await wait(() => !daily.open);
    };
    const ink = () => getComputedStyle(document.documentElement).getPropertyValue("--ink").trim();
    const basis = () => getComputedStyle(document.querySelector("#tabs .tab.active")).flexBasis;

    const loaded = () => current()?.title === "Daily content fixture";
    await wait(() => state?.regular && state.live && current()?.address?.endsWith("/daily-content") && loaded());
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
        const baseline = await sample();
        const normalInk = ink();
        const normalBasis = basis();
        check(samePage() && baseline >= 120 && normalInk && parseFloat(normalBasis) > 164
            && state.daily.zoom === 100 && !state.daily.contrast && !state.compact);

        contentStage = "zoom-apply";
        await set("zoom", "125", () => state.daily.zoom === 125, "zoom-close");
        const zoomed = await measure("zoom", samePage, width => width / baseline >= .77 && width / baseline <= .83);
        check(ink() === normalInk && basis() === normalBasis);
        contentStage = "restore-apply";
        await set("zoom", "100", () => state.daily.zoom === 100, "restore-close");
        const restored = await measure("restore", samePage, width => near(width, baseline));
        window.ipc.postMessage(`daily-content-width:${locale}:${baseline}:${zoomed}:${restored}`);

        contentStage = "contrast";
        await set("contrast", "true", () => state.daily.contrast === true);
        check(samePage() && near(await sample(), baseline) && ink() !== normalInk && basis() === normalBasis);
        await set("contrast", "false", () => state.daily.contrast === false);
        check(ink() === normalInk);

        contentStage = "density";
        await set("density", "compact", () => state.compact === true);
        check(samePage() && near(await sample(), baseline) && basis() === "164px" && ink() === normalInk);
        await set("density", "normal", () => state.compact === false);
        check(samePage() && near(await sample(), baseline) && basis() === normalBasis);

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
        await wait(() => state.live && current().address === target && loaded());
        check(state.active === tab && tabIds() === ids);
        await set("search", "off", () => state.daily.search === "off");
        check(current().address === target && state.active === tab && tabIds() === ids);
    }
    window.ipc.postMessage("daily-content-ok");
})().catch(() => window.ipc.postMessage("daily-content-error:" + contentStage));
