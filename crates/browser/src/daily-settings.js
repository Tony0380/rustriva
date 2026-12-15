(() => {
    "use strict";

    const dialog = byId("daily-settings-dialog");
    const body = byId("daily-settings-body");
    const heading = byId("daily-settings-title");
    const closeButton = byId("daily-settings-close");
    const settingsButton = byId("daily-settings");
    const setup = byId("daily-setup");
    const setupOpen = byId("daily-setup-open");
    const finish = byId("daily-setup-finish");
    const defaultButton = byId("daily-default");
    const status = byId("daily-settings-status");
    const density = byId("daily-density");
    const textSave = byId("daily-text-save");
    const textCancel = byId("daily-text-cancel");
    const textStatus = byId("daily-text-status");
    const fields = ["startup", "search", "zoom", "contrast"];
    const routes = new Map([
        ["daily-favorites", "favorites"], ["daily-history", "desktop-history"],
        ["daily-import", "preview"], ["daily-import-history", "import-history"],
    ]);
    let view;
    let origin;
    let pending;
    let closing = false;
    let nextRoute;
    let textSaving = false;
    let renderedLanguage;

    const available = () => Boolean(state?.daily?.regular && !temporary() && !needsRepair());
    const offersSetup = daily => Boolean(daily?.regular && !daily.completed && daily.onboardingAvailable !== false);

    function routeAvailable(target) {
        if (!available() || (view && !view.regular)) return false;
        if (target === "desktop-history") return Boolean(state.desktop && !byId("desktop-view")?.hidden && byId(target));
        const control = byId(target);
        return Boolean(control && !control.hidden && !control.disabled);
    }

    function renderControls() {
        const text = labels.daily;
        const regular = available() && view.regular;
        const managed = view.managed || [];
        const scope = byId("daily-scope");
        scope.textContent = text.unavailable;
        scope.hidden = regular;

        for (const key of fields) {
            const control = byId(`daily-${key}`);
            const note = byId(`daily-${key}-note`);
            control.value = String(view[key]);
            control.disabled = !regular || managed.includes(key);
            note.textContent = managed.includes(key) ? text.managed : (text[key + "Note"] || "");
            note.hidden = !note.textContent;
        }
        density.value = state.compact ? "compact" : "normal";
        density.disabled = !regular || state.compactManaged;
        const densityNote = byId("daily-density-note");
        densityNote.textContent = state.compactManaged ? text.managed : "";
        densityNote.hidden = !state.compactManaged;

        for (const [id, target] of routes) byId(id).disabled = !routeAvailable(target);
        const dataNote = byId("daily-data-notice");
        dataNote.hidden = [...routes.keys()].every(id => !byId(id).disabled);
        dataNote.textContent = regular && (state.favoriteEnabled === false || state.importsEnabled === false)
            ? text.dataManaged : text.dataUnavailable;
        for (const id of routes.keys()) {
            const control = byId(id);
            if (control.disabled) control.setAttribute("aria-describedby", dataNote.id);
            else control.removeAttribute("aria-describedby");
        }

        defaultButton.disabled = !regular || view.defaultAvailable !== true || managed.includes("default");
        textSave.disabled = !regular || view.textSaveAvailable !== true || textSaving;
        textCancel.hidden = !textSaving;
        byId("daily-default-note").textContent = managed.includes("default") ? text.managed
            : defaultButton.disabled ? text.defaultUnavailable : text.defaultNote;
        finish.hidden = !regular || !offersSetup(view) || !offersSetup(state.daily);
    }

    function begin(saving) {
        pending = saving;
        body.setAttribute("aria-busy", "true");
        status.textContent = saving === "default" ? labels.daily.openingSystem : labels.daily.saving;
    }

    function settle(error) {
        const operation = pending;
        pending = undefined;
        body.removeAttribute("aria-busy");
        const text = labels.daily;
        status.textContent = error ? (Object.hasOwn(text.errors, error) ? text.errors[error] : text.unavailable)
            : operation && operation !== "default" ? text.saved : "";
    }

    window.renderDailyShell = (snapshot, previous) => {
        const daily = snapshot.daily;
        document.documentElement.toggleAttribute("data-daily-contrast", daily?.contrast === true);
        if (snapshot.language !== renderedLanguage) {
            for (const node of document.querySelectorAll("[data-daily-copy]")) {
                node.textContent = labels.daily[node.dataset.dailyCopy];
            }
            settingsButton.textContent = labels.daily.title;
            renderedLanguage = snapshot.language;
        }
        settingsButton.hidden = !daily?.regular;
        settingsButton.disabled = !available();
        label(settingsButton, settingsButton.disabled ? labels.dailyUnavailable : labels.daily.title);

        const setupHadFocus = setup.contains(document.activeElement);
        setup.hidden = !available() || !offersSetup(daily) || snapshot.live || Boolean(currentAddress(snapshot));
        if (setup.hidden && setupHadFocus) (snapshot.live ? address : start).focus();

        if (dialog.open && view) {
            const focused = document.activeElement;
            if (daily) view = { ...view, ...daily };
            renderControls();
            if (focused.disabled || focused.hidden) closeButton.focus();
            if (pending === "density" && previous?.compact !== snapshot.compact) settle();
        }
    };

    window.dailySettingsActive = () => Boolean(origin || dialog.open);

    window.openDailySettings = from => {
        if (!available()) return window.notice("dailyUnavailable");
        if (window.dailySettingsActive() || document.querySelector("dialog[open]") || window.desktopFeatureActive?.()
            || importPending || favoritePending) return;
        origin = from;
        raw("daily-settings");
    };

    function close(route) {
        if (!dialog.open || closing) return;
        closing = true;
        nextRoute = route;
        raw("daily-settings-close");
    }

    window.renderDailySettings = next => {
        if (!next) {
            if (!origin && !dialog.open) return;
            const focus = origin;
            const route = nextRoute;
            origin = view = pending = nextRoute = undefined;
            closing = false;
            body.removeAttribute("aria-busy");
            status.textContent = "";
            textSaving = false;
            textStatus.textContent = "";
            hidePanel();
            if (dialog.open) dialog.close();
            const target = focus?.getClientRects().length ? focus : byId("options");
            if (focus) target.focus();
            if (route && routeAvailable(route)) byId(route).click();
            return;
        }
        if (!state || closing) return;
        const focused = document.activeElement;
        view = next;
        renderControls();
        if (!dialog.open) {
            hidePanel();
            byId("message").hidden = true;
            body.scrollTop = 0;
            dialog.showModal();
            heading.focus();
        } else if (focused.disabled || focused.hidden) closeButton.focus();
        if (pending !== "density" || next.error) settle(next.error);
    };

    // Generic host notices can also report a stale intent before dispatch.
    window.dailySettingsNotice = code => {
        if (!["staleAction", "error", "saveError", "policyDenied"].includes(code)) return;
        if (dialog.open && (pending || closing)) {
            closing = false;
            nextRoute = undefined;
            renderControls();
            settle();
            status.textContent = labels[code];
        } else if (origin && !dialog.open) {
            origin = undefined;
        }
    };

    settingsButton.onclick = () => window.openDailySettings(byId("options"));
    setupOpen.onclick = () => window.openDailySettings(setupOpen);
    byId("daily-setup-dismiss").onclick = () => {
        if (available() && offersSetup(state.daily)) raw("daily-setup-dismiss");
    };
    finish.onclick = () => {
        if (pending || closing || !view || !offersSetup(view)) return;
        begin("setup");
        raw("daily-setup-dismiss");
    };
    defaultButton.onclick = () => {
        if (pending || closing || defaultButton.disabled) return;
        begin("default");
        raw("daily-default");
    };
    closeButton.onclick = () => close();
    textSave.onclick = () => { if (!textSave.disabled && !pending && !closing) raw("daily-text-save"); };
    textCancel.onclick = () => { if (textSaving && !closing) raw("daily-text-cancel"); };
    window.dailyTextSaveStatus = code => {
        const messages = labels.daily.textSaveStatus;
        if (!dialog.open || !Object.hasOwn(messages, code)) return;
        const focused = document.activeElement;
        textSaving = code === "saving";
        textStatus.textContent = messages[code];
        renderControls();
        if (focused === textCancel && textCancel.hidden) (textSave.disabled ? closeButton : textSave).focus();
        if (focused === textSave && textSaving) textCancel.focus();
    };

    for (const key of fields) {
        const control = byId(`daily-${key}`);
        control.onchange = () => {
            if (!view) return;
            const input = control.value;
            if (pending || closing || control.disabled) {
                control.value = String(view[key]);
                return;
            }
            const value = key === "zoom" ? Number(input) : key === "contrast" ? input === "true" : input;
            begin(key);
            send("daily", { operation: "set", key, value });
        };
    }
    density.onchange = () => {
        const enabled = density.value === "compact";
        if (pending || closing || density.disabled || enabled === state.compact) {
            density.value = state.compact ? "compact" : "normal";
            return;
        }
        begin("density");
        byId("compact").click();
    };
    for (const [id, target] of routes) {
        byId(id).onclick = () => { if (!pending && routeAvailable(target)) close(target); };
    }

    dialog.addEventListener("cancel", event => {
        event.preventDefault();
        close();
    });
    dialog.addEventListener("keydown", event => {
        event.stopPropagation();
        if (event.defaultPrevented || event.isComposing) return;
        if (event.key === "Escape") {
            event.preventDefault();
            if (!event.repeat) close();
        } else if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
            const controls = [...dialog.querySelectorAll("button:enabled, select:enabled")]
                .filter(control => control.getClientRects().length);
            const first = controls[0];
            const last = controls.at(-1);
            if (document.activeElement === heading || document.activeElement === (event.shiftKey ? first : last)) {
                event.preventDefault();
                (event.shiftKey ? last : first).focus();
            }
        } else if (event.repeat && ["Enter", " "].includes(event.key)) event.preventDefault();
    });

    // The host may have projected its first snapshot before this script ran.
    if (state) window.renderDailyShell(state);
})();
