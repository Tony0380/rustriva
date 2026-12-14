// Runs in the bundled, isolated test toolbar only.
(async () => {
    const wait = async check => {
        while (!check()) await new Promise(resolve => setTimeout(resolve, 40));
    };
    const get = id => document.getElementById(id);
    await wait(() => get("tabs").childElementCount === 1 && get("logo").naturalWidth > 0);
    get("workspaces").value = "new";
    get("workspaces").dispatchEvent(new Event("change"));
    get("name").value = "Synthetic";
    get("creator").requestSubmit();
    await wait(() => get("space-name").textContent === "Synthetic");
    get("add").click();
    await wait(() => get("tabs").childElementCount === 2);
    get("language").click();
    await wait(() => document.documentElement.lang === "it" && get("tabs").textContent.includes("Nuova scheda"));
    get("save").click();
    await wait(() => get("message").textContent === "Aree di lavoro salvate");
    window.ipc.postMessage("verified");
})();
