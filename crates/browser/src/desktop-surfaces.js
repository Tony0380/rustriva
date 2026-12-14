(() => {
    "use strict";

    const text = {
        en: {
            view: "View", vertical: "Vertical tabs", history: "History", reader: "Read page",
            translate: "Translate", translation: "Page translation is unavailable in this build.",
            split: "Split view", splitWith: "Split with…", unsplit: "Close split", splitUnavailable: "Load two tabs in this workspace to use split view.",
            close: "Close", cancel: "Cancel", open: "Open in new tab", clear: "Clear history…",
            visit: number => `Visit ${number}`,
            empty: "No pages in this profile’s history.", clearHeading: "Clear this profile’s history?",
            clearDetail: "This removes the history list. Your open tabs and favorites stay available.",
            clearConfirm: "Clear history", reading: "Reading view", readerEmpty: "This page has no readable text.",
            readingLoading: "Reading this page…",
            truncated: "This view shows only the first part of the page.",
            stale: "History changed. Review the updated entries before trying again.",
            unavailable: "This action is unavailable. Try again from the View menu.",
        },
        it: {
            view: "Vista", vertical: "Schede verticali", history: "Cronologia", reader: "Leggi pagina",
            translate: "Traduci", translation: "La traduzione delle pagine non è disponibile in questa versione.",
            split: "Vista divisa", splitWith: "Dividi con…", unsplit: "Chiudi vista divisa", splitUnavailable: "Carica due schede in quest’area di lavoro per usare la vista divisa.",
            close: "Chiudi", cancel: "Annulla", open: "Apri in una nuova scheda", clear: "Cancella cronologia…",
            visit: number => `Visita ${number}`,
            empty: "La cronologia di questo profilo è vuota.", clearHeading: "Cancellare la cronologia di questo profilo?",
            clearDetail: "L’elenco della cronologia verrà rimosso. Le schede aperte e i preferiti resteranno disponibili.",
            clearConfirm: "Cancella cronologia", reading: "Vista di lettura", readerEmpty: "La pagina non contiene testo leggibile.",
            readingLoading: "Lettura della pagina…",
            truncated: "Questa vista mostra solo la prima parte della pagina.",
            stale: "La cronologia è cambiata. Controlla l’elenco aggiornato prima di riprovare.",
            unavailable: "Azione non disponibile. Riprova dal menu Vista.",
        },
    };

    const viewButton = button("", showTools);
    viewButton.id = "desktop-view";
    viewButton.hidden = true;
    viewButton.setAttribute("aria-controls", "desktop-tools");
    viewButton.setAttribute("aria-expanded", "false");
    byId("save").before(viewButton);

    const tools = document.createElement("div");
    tools.id = "desktop-tools";
    tools.className = "row tools";
    tools.hidden = true;
    tools.setAttribute("role", "group");
    tools.innerHTML = '<div id="desktop-actions"></div><p id="desktop-capability" tabindex="-1" hidden></p>';
    byId("cancel").before(tools);
    const actions = byId("desktop-actions");
    const capabilities = byId("desktop-capability");
    const vertical = button("", () => {
        const enabled = !state.desktop?.vertical;
        hidePanel(true);
        send("desktop", { operation: "vertical", enabled });
    });
    vertical.id = "desktop-vertical";
    const history = button("", () => open("history"));
    history.id = "desktop-history";
    const reader = button("", () => open("reader"));
    reader.id = "desktop-reader";
    const translate = button("", () => {
        actions.hidden = true;
        capabilities.hidden = false;
        capabilities.focus();
    });
    translate.id = "desktop-translate";
    const split = document.createElement("select");
    split.id = "desktop-split";
    split.onchange = () => {
        const target = split.value;
        split.selectedIndex = 0;
        hidePanel(true);
        if (target === "close") send("desktop", { operation: "unsplit" });
        else if (target) send("desktop", { operation: "split", tab: Number(target) });
    };
    actions.append(vertical, split, history, reader, translate);

    const dialog = document.createElement("dialog");
    dialog.id = "desktop-surface";
    dialog.setAttribute("aria-labelledby", "desktop-surface-heading");
    dialog.innerHTML = `<header><h2 id="desktop-surface-heading" tabindex="-1" autofocus></h2></header>
        <div id="desktop-surface-body" role="region" aria-labelledby="desktop-surface-heading"></div>
        <footer><output id="desktop-surface-status" aria-live="polite"></output></footer>`;
    document.body.append(dialog);
    const heading = byId("desktop-surface-heading");
    const body = byId("desktop-surface-body");
    const status = byId("desktop-surface-status");
    const clearButton = button("", confirmClear, "desktop-clear");
    clearButton.id = "desktop-clear";
    const closeButton = button("", close);
    closeButton.id = "desktop-surface-close";
    dialog.querySelector("footer").append(clearButton, closeButton);

    let copy = text.en;
    let pending = false;
    let showing;
    let confirming = false;
    let origin;
    let splitOptions;

    function setButton(node, title) {
        node.firstElementChild.textContent = title;
        label(node, title);
    }

    function showTools() {
        if (panel?.row === tools) return hidePanel(true);
        actions.hidden = false;
        capabilities.hidden = true;
        showPanel(tools, viewButton.id);
        viewButton.setAttribute("aria-expanded", "true");
        vertical.focus();
    }

    new MutationObserver(() => viewButton.setAttribute("aria-expanded", String(!tools.hidden)))
        .observe(tools, { attributes: true, attributeFilter: ["hidden"] });

    window.renderDesktopFeatures = snapshot => {
        const features = snapshot.desktop;
        const enabled = Boolean(features && !temporary(snapshot) && snapshot.persistence === "applied");
        document.body.classList.toggle("desktop-vertical", Boolean(features?.vertical));
        viewButton.hidden = !enabled;
        if (!enabled) {
            if (panel?.row === tools) hidePanel();
            if (dialog.open || pending) window.renderDesktopFeature(null);
            viewButton.setAttribute("aria-expanded", "false");
            return;
        }
        copy = text[snapshot.language] || text.en;
        for (const [node, title] of [
            [viewButton, copy.view], [vertical, copy.vertical], [history, copy.history],
            [reader, copy.reader], [translate, copy.translate],
        ]) setButton(node, title);
        tools.setAttribute("aria-label", copy.view);
        viewButton.setAttribute("aria-expanded", String(!tools.hidden));
        capabilities.textContent = copy.translation;
        vertical.setAttribute("aria-pressed", String(Boolean(features.vertical)));
        reader.disabled = !features.canRead;
        const peer = snapshot.tabs.find(tab => tab.id === features.split);
        const candidates = new Set(features.splitCandidates);
        const available = snapshot.tabs.filter(tab => tab.id !== snapshot.active && candidates.has(tab.id));
        const options = [[peer ? copy.split + " · " + tabTitle(peer) : copy.splitWith, ""]];
        if (peer) options.push([copy.unsplit, "close"]);
        else for (const tab of available) {
            const position = snapshot.tabs.indexOf(tab) + 1;
            options.push([`${position}. ${tabTitle(tab)}`, String(tab.id)]);
        }
        const optionKey = JSON.stringify(options);
        if (splitOptions !== optionKey) {
            splitOptions = optionKey;
            split.replaceChildren(...options.map(([title, value]) => new Option(title, value)));
            split.options[0].disabled = true;
            split.selectedIndex = 0;
        }
        split.disabled = !peer && available.length === 0;
        label(split, copy.split);
        if (split.disabled) split.title = copy.splitUnavailable;
        if (features.vertical) {
            scrollLeft.hidden = scrollRight.hidden = true;
            if (!dialog.open) revealTab();
        }
    };

    function open(kind) {
        if (pending || dialog.open || document.querySelector("dialog[open]")) return;
        origin = viewButton;
        hidePanel(true);
        request(kind);
    }

    function request(operation, args = {}) {
        if (pending) return;
        pending = true;
        if (dialog.open) {
            dialog.setAttribute("aria-busy", "true");
            for (const node of dialog.querySelectorAll("button")) node.disabled = true;
        }
        send("desktop", { operation, ...args });
    }

    function addParagraph(value, className = "") {
        const node = document.createElement("p");
        node.className = className;
        node.dir = "auto";
        node.textContent = value;
        body.append(node);
    }

    function renderHistory(entries) {
        if (!entries.length) return addParagraph(copy.empty, "desktop-empty");
        const list = document.createElement("ol");
        list.id = "desktop-history-list";
        const addresses = new Map();
        for (const { address } of entries) addresses.set(address, (addresses.get(address) || 0) + 1);
        for (const [index, entry] of entries.entries()) {
            const row = document.createElement("li");
            const detail = document.createElement("div");
            const line = document.createElement("div");
            const title = document.createElement("bdi");
            const address = document.createElement("bdi");
            title.textContent = entry.title || entry.address.replace(/^https?:\/\/([^/?#]+).*$/i, "$1");
            title.title = title.textContent;
            address.dir = "ltr";
            address.textContent = entry.address;
            address.title = entry.address;
            line.className = "desktop-history-title";
            line.append(title);
            const visit = copy.visit(index + 1);
            if (addresses.get(entry.address) > 1) {
                const marker = document.createElement("span");
                marker.textContent = visit;
                line.append(marker);
            }
            detail.append(line, address);
            const action = button(copy.open, () => request("history_open", { entry: entry.id }));
            action.setAttribute("aria-label", `${copy.open} · ${title.textContent} · ${visit}`);
            row.append(detail, action);
            list.append(row);
        }
        body.append(list);
    }

    function renderReader(view) {
        if (view.loading) {
            status.textContent = copy.readingLoading;
            return;
        }
        const title = document.createElement("h3");
        title.dir = "auto";
        title.textContent = view.title || "";
        if (title.textContent) body.append(title);
        for (const paragraph of view.paragraphs || []) addParagraph(paragraph);
        if (!view.paragraphs?.length && !view.error) addParagraph(copy.readerEmpty, "desktop-empty");
        if (view.truncated) status.textContent = copy.truncated;
    }

    function confirmClear() {
        if (confirming) return request("history_clear", { revision: showing.revision });
        confirming = true;
        setView();
        closeButton.focus();
    }

    function close() {
        if (pending) return;
        if (confirming) {
            confirming = false;
            setView();
            clearButton.focus();
        } else request(showing.kind === "history" ? "history_close" : "reader_close");
    }

    function setView() {
        const view = showing;
        const isHistory = view.kind === "history";
        dialog.dataset.kind = confirming ? "confirm-history" : view.kind;
        heading.textContent = confirming ? copy.clearHeading : isHistory ? copy.history : copy.reading;
        const entries = view.entries || [];
        clearButton.hidden = !isHistory || !entries.length || typeof view.revision !== "string";
        clearButton.disabled = closeButton.disabled = false;
        if (confirming) clearButton.before(closeButton);
        else clearButton.after(closeButton);
        setButton(clearButton, confirming ? copy.clearConfirm : copy.clear);
        setButton(closeButton, confirming || view.loading ? copy.cancel : copy.close);
        status.textContent = "";
        body.replaceChildren();
        if (confirming) addParagraph(copy.clearDetail);
        else if (isHistory) {
            if (entries.length || !view.error) renderHistory(entries);
        }
        else renderReader(view);
        if (view.error) status.textContent = ["conflict", "stale"].includes(view.error) ? copy.stale : copy.unavailable;
        body.scrollTop = 0;
        updateScrollable();
    }

    window.renderDesktopFeature = view => {
        if (!state?.desktop || temporary(state) || state.persistence !== "applied") view = null;
        const keepCloseFocus = showing?.loading && document.activeElement === closeButton;
        pending = false;
        confirming = false;
        dialog.removeAttribute("aria-busy");
        showing = view;
        if (!view) {
            if (dialog.open) dialog.close();
            body.replaceChildren();
            status.textContent = "";
            if (origin && !origin.hidden) origin.focus();
            origin = undefined;
            return;
        }
        setView();
        if (!dialog.open) dialog.showModal();
        updateScrollable();
        (keepCloseFocus ? closeButton : heading).focus();
    };
    window.desktopFeatureActive = () => Boolean(pending || dialog.open);

    dialog.addEventListener("cancel", event => {
        event.preventDefault();
        close();
    });
    dialog.addEventListener("keydown", event => {
        event.stopPropagation();
        if (event.isComposing || event.defaultPrevented) return;
        if (event.key === "Escape") {
            event.preventDefault();
            if (!event.repeat) close();
        } else if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
            const controls = [...dialog.querySelectorAll("button:enabled, [tabindex='0']")]
                .filter(node => node.getClientRects().length);
            if (!controls.length || document.activeElement === heading ||
                document.activeElement === (event.shiftKey ? controls[0] : controls.at(-1))) {
                event.preventDefault();
                (event.shiftKey ? controls.at(-1) : controls[0])?.focus();
            }
        }
    });
    function updateScrollable() {
        body.tabIndex = body.scrollHeight > body.clientHeight ? 0 : -1;
    }
    window.addEventListener("resize", () => { if (dialog.open) updateScrollable(); });

    bar.addEventListener("keydown", event => {
        if (!state?.desktop?.vertical || !event.target.matches?.(".choose") ||
            event.isComposing || event.repeat || event.altKey || event.shiftKey || event.ctrlKey || event.metaKey) return;
        const direction = { ArrowUp: -1, ArrowDown: 1 }[event.key];
        if (!direction) return;
        event.preventDefault();
        const tabs = visibleTabs();
        const index = tabs.findIndex(tab => tab.id === state.active);
        if (tabs.length > 1) byId("tab-" + tabs[(index + direction + tabs.length) % tabs.length].id).click();
    });
})();
