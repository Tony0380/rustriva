"use strict";

const byId = id => document.getElementById(id);
// Structural actions belong to the displayed selection, even if delivery
// is delayed until the focused window changes twice.
const raw = action => window.ipc.postMessage(state?.intent
    ? state.intent + ":" + state.active + ":" + action : action);
const send = (kind, args) => raw(JSON.stringify(args ? { [kind]: args } : kind));
const address = byId("url");
const start = byId("address");
const workspace = byId("workspaces");
const creator = byId("creator");
const itemName = byId("name");
const colors = byId("colors");
const bar = byId("tabs");
const macOS = navigator.platform.startsWith("Mac");
let state;
let labels;
let clearMessage;
let panel;

function label(node, text) {
    node.title = text;
    node.setAttribute("aria-label", text);
}

function button(text, onClick, className = "") {
    const node = document.createElement("button");
    const span = document.createElement("span");
    span.textContent = text;
    node.className = className;
    node.type = "button";
    node.append(span);
    node.onclick = onClick;
    return node;
}

// Contextual tools replace the navigation row, including when a page owns the rest of the window.
function hidePanel(restore = false) {
    if (!panel) return;
    const { row, origin } = panel;
    panel = undefined;
    row.hidden = true;
    byId("navigation").hidden = byId("location").hidden = false;
    byId("cancel").hidden = true;
    byId("cancel").textContent = "×";
    byId("cancel").removeAttribute("aria-describedby");
    byId("options").setAttribute("aria-expanded", "false");
    byId("help").setAttribute("aria-expanded", "false");
    byId("windows").setAttribute("aria-expanded", "false");
    bar.querySelector(".target")?.classList.remove("target");
    bar.querySelector(".actions")?.setAttribute("aria-expanded", "false");
    itemName.value = "";
    clearNameError();
    if (restore) (byId(origin) || bar.querySelector(".active .choose")).focus();
}

function showPanel(row, origin, id) {
    hidePanel();
    panel = { row, origin, id };
    byId("message").hidden = true;
    byId("navigation").hidden = byId("location").hidden = true;
    row.hidden = byId("cancel").hidden = false;
}

function editName(origin, command, id, value = "", color) {
    showPanel(creator, origin, id);
    panel.command = command;
    const group = command === "group_tab" || command === "edit_group";
    const action = {
        create_workspace: state.labels[6], rename_workspace: labels.rename,
        group_tab: labels.newGroup, edit_group: labels.editGroup,
    }[command];
    creator.setAttribute("aria-label", action);
    byId("name-label").textContent = action;
    itemName.value = value;
    label(itemName, group ? labels.groupName : labels.name);
    itemName.placeholder = itemName.title;
    byId("create").textContent = value ? labels.apply : labels.create;
    colors.hidden = !group;
    if (group) {
        colors.replaceChildren();
        colors.setAttribute("aria-label", labels.color);
        for (const key of ["blue", "red", "green", "yellow", "purple", "orange", "grey"]) {
            const radio = document.createElement("input");
            radio.type = "radio";
            radio.name = "color";
            radio.value = radio.dataset.color = key;
            radio.checked = key === (color || "blue");
            label(radio, labels[key]);
            colors.append(radio);
        }
    }
    itemName.focus();
    itemName.select();
}

function clearNameError() {
    itemName.removeAttribute("aria-invalid");
    const message = byId("message");
    if (["missingName", "missingGroup", "invalidName"].includes(message.dataset.code)) message.hidden = true;
}

itemName.oninput = clearNameError;
creator.onsubmit = event => {
    event.preventDefault();
    const name = itemName.value.trim();
    if (!name || [...name].length > 40 || /\p{Cc}/u.test(name)) {
        itemName.setAttribute("aria-invalid", "true");
        itemName.focus();
        window.notice(name ? "invalidName" : colors.hidden ? "missingName" : "missingGroup");
        return;
    }
    const { id, command } = panel;
    const args = { id, name };
    if (!colors.hidden) args.color = colors.querySelector(":checked").value;
    hidePanel(true);
    send(command, args);
};
function cancelPanel() {
    if (panel?.row !== byId("help-actions")) return hidePanel(true);
    byId("options").click();
    byId("help").focus();
}

byId("cancel").onclick = cancelPanel;

function workspaceList() {
    workspace.replaceChildren();
    byId("spaces").replaceChildren();
    for (const w of state.spaces) {
        const current = w.id === state.space;
        if (current) byId("space-name").textContent = w.name;
        workspace.add(new Option(w.name, String(w.id), false, current));
        const pick = button(w.name, () => send("select_workspace", { id: w.id }), current ? "current" : "");
        pick.setAttribute("aria-pressed", String(current));
        pick.title = w.name;
        byId("spaces").append(pick);
    }
    const actions = document.createElement("optgroup");
    actions.label = byId("space-name").textContent;
    const add = "+ " + state.labels[6];
    const remove = new Option(labels.remove, "delete");
    remove.disabled = state.spaces.length === 1;
    actions.append(new Option(add, "new"), new Option(labels.rename, "rename"), remove);
    workspace.append(actions);
    const create = button(add, () => editName("new-workspace", "create_workspace"));
    create.id = "new-workspace";
    byId("spaces").append(create);
}

workspace.onchange = () => {
    const action = workspace.value;
    workspace.value = String(state.space);
    const name = byId("space-name").textContent;
    hidePanel();
    if (action === "new") editName(workspace.id, "create_workspace");
    else if (action === "rename") editName(workspace.id, "rename_workspace", state.space, name);
    else if (action === "delete") {
        if (state.spaces.length < 2) return;
        showPanel(byId("delete-workspace"), workspace.id, state.space);
        byId("delete-name").title = byId("delete-name").textContent = name;
        byId("delete-help").textContent = labels.warning;
        panel.row.setAttribute("aria-labelledby", "delete-name delete-help");
        byId("cancel").setAttribute("aria-describedby", "delete-name delete-help");
        byId("cancel").textContent = labels.cancel;
        byId("cancel").focus();
    } else send("select_workspace", { id: Number(action) });
};
byId("confirm").onclick = () => {
    const id = panel.id;
    hidePanel(true);
    if (id === state.space && state.spaces.length > 1) send("delete_workspace", { id });
};

byId("options").onclick = () => {
    showPanel(byId("settings"), "options");
    byId("options").setAttribute("aria-expanded", "true");
    (byId("settings").querySelector("button:enabled:not([hidden])") || byId("cancel")).focus();
};
byId("compact").onclick = () => {
    if (!state.compactManaged) send("compact", { enabled: !state.compact });
};

// The toolbar belongs to windowId even when another window has focus.
const windowButton = byId("windows");
const focusWindow = byId("window-focus");
const moveWindow = byId("window-move");
const moveWorkspace = byId("window-workspace");
const narrowWindow = matchMedia("(max-width: 720px)");
const temporary = (snapshot = state) => snapshot.agent || snapshot.private || snapshot.isolated;
const otherProfile = () => state.profile === 1 ? 2 : 1;
const needsRepair = () => !windowButton.hidden && state.persistence !== "applied";

function windowDestinations() {
    if (!state || windowButton.hidden) return;
    for (const [select, text, short] of [
        [focusWindow, labels.switchWindow, labels.switchShort],
        [moveWindow, labels.moveWindow, labels.moveTabShort],
        [moveWorkspace, labels.moveWorkspace, labels.moveSpaceShort],
    ]) {
        const prompt = new Option(narrowWindow.matches ? short : text, "", true, true);
        prompt.disabled = true;
        select.replaceChildren(prompt);
        for (const w of state.windows) {
            if (w.id === state.windowId || (w.closed && select !== focusWindow)) continue;
            const suffix = w.active && select === focusWindow ? " · " + labels.activeWindow : "";
            select.add(new Option(w.closed ? labels.reopenWindow(w.id) : labels.windowName(w.id) + suffix, String(w.id)));
        }
    }
}
narrowWindow.onchange = windowDestinations;

function windowControls(prev) {
    const here = !temporary() && state.windows?.find(w => w.id === state.windowId);
    const mode = byId("session-mode");
    mode.hidden = state.agent || !(state.private || state.isolated);
    mode.textContent = state.isolated ? labels.isolatedMode : labels.privateMode;
    mode.title = labels.temporaryMode;
    windowButton.hidden = !here;
    const blocked = needsRepair();
    for (const id of ["tabs", "workspaces", "add", "navigation", "start", "spaces"]) byId(id).inert = blocked;
    const save = byId("save");
    save.hidden = state.agent;
    save.disabled = Boolean(temporary() || blocked);
    label(save, temporary() ? labels.temporaryMode : blocked ? labels.repair : here ? labels.saveNow : labels.save);
    if (panel?.origin === "windows") {
        if (!here || prev.windowId !== state.windowId || prev.profile !== state.profile ||
            (panel.row === byId("window-confirm") && (state.persistence !== prev.persistence
                || (panel.command === "window-forget" && state.windows.length < 2)))) hidePanel(Boolean(here));
    } else if (blocked) {
        hidePanel();
    }
    if (!here) return;
    const status = labels.persistence[state.persistence];
    const managed = state.managed;
    const name = labels.windowName(here.id) + (here.active ? " · " + labels.activeWindow : "");
    const profile = labels.profile(state.profile);
    windowButton.dataset.active = String(here.active);
    windowButton.dataset.profile = state.profile;
    windowButton.dataset.windowId = here.id;
    windowButton.dataset.persistence = state.persistence;
    byId("profile-name").textContent = profile;
    byId("managed").hidden = !managed;
    byId("window-name").textContent = labels.windowName(here.id);
    byId("window-repair").classList.toggle("required", blocked);
    if (byId("persistence").textContent !== status) byId("persistence").textContent = status;
    label(windowButton, [labels.windows, profile, name, status, managed && labels.managed].filter(Boolean).join(" · "));
    byId("window-actions").setAttribute("aria-label", windowButton.title);
    const only = state.windows.length === 1;
    for (const control of [focusWindow, moveWindow, moveWorkspace, byId("window-new"), byId("window-forget")]) {
        control.hidden = control.disabled = blocked;
    }
    if (only) focusWindow.disabled = byId("window-forget").disabled = true;
    const destination = state.windows.some(w => w.id !== here.id && !w.closed);
    moveWindow.disabled = blocked || !destination || !state.canMoveTab || state.live;
    moveWorkspace.disabled = blocked || !destination || !state.canMoveWorkspace || state.live;
    byId("window-rollback").hidden = state.persistence !== "dirty";
    label(focusWindow, labels.switchWindow);
    for (const [select, action, reason] of [[moveWindow, labels.moveWindow, labels.moveUnavailable],
        [moveWorkspace, labels.moveWorkspace, labels.workspaceUnavailable]]) {
        label(select, !select.disabled ? action : action + " " + (destination ? reason : labels.noDestination));
    }
    if (!prev || temporary(prev) || prev.language !== state.language || prev.windowId !== here.id
        || JSON.stringify(prev.windows) !== JSON.stringify(state.windows)) windowDestinations();
    for (const [id, text] of [
        ["window-new", labels.newWindow], ["window-private", labels.newPrivate],
        ["window-profile", labels.openProfile(otherProfile())],
        ["window-repair", state.persistence === "applied" ? labels.reloadLayout : labels.repair],
        ["window-forget", labels.forget], ["window-rollback", labels.rollback],
    ]) {
        label(byId(id), text);
        byId(id).querySelector("span").textContent = text;
    }
}

windowButton.onclick = () => {
    if (windowButton.hidden) return;
    if (panel?.row === byId("window-actions")) return hidePanel(true);
    showPanel(byId("window-actions"), "windows");
    windowButton.setAttribute("aria-expanded", "true");
    (needsRepair() ? byId("window-repair")
        : focusWindow.disabled ? byId("window-new") : focusWindow).focus();
};
function windowAction(command) {
    if (windowButton.hidden || panel?.origin !== "windows") return;
    hidePanel(true);
    raw(command);
}
for (const select of [focusWindow, moveWindow, moveWorkspace]) {
    select.onchange = () => {
        const id = Number(select.value);
        select.selectedIndex = 0;
        if (select.disabled || id === state.windowId || panel?.row !== byId("window-actions")) return;
        const destination = state.windows.find(w => w.id === id);
        if (!destination || (destination.closed && select !== focusWindow)) return window.notice("moveError");
        windowAction(select.id + ":" + id);
    };
}
for (const id of ["window-new", "window-private", "window-repair"]) byId(id).onclick = () => windowAction(id);
byId("window-profile").onclick = () => windowAction("window-profile:" + otherProfile());
for (const action of ["forget", "rollback"]) {
    const command = "window-" + action;
    const rollback = action === "rollback";
    const allowed = () => !windowButton.hidden && (rollback ? state.persistence === "dirty"
        : !needsRepair() && state.windows.length > 1);
    byId(command).onclick = () => {
        if (panel?.row !== byId("window-actions") || !allowed()) return;
        showPanel(byId("window-confirm"), "windows", state.windowId);
        panel.command = command;
        byId("window-question").textContent = rollback ? labels.rollbackTitle : labels.forgetTitle(state.windowId);
        byId("window-help").textContent = rollback ? labels.rollbackHelp : labels.forgetHelp;
        byId("forget-confirm").hidden = rollback;
        byId("rollback-confirm").hidden = !rollback;
        byId(action + "-confirm").textContent = rollback ? labels.rollbackAction : labels.forgetAction;
        byId("cancel").setAttribute("aria-describedby", "window-question window-help");
        byId("cancel").textContent = labels.cancel;
        byId("cancel").focus();
    };
    byId(action + "-confirm").onclick = () => {
        if (panel?.command === command && panel.id === state.windowId && allowed()) windowAction(command);
    };
}

// The native chooser, store and full destinations stay in Rust. A reviewed
// item is identified only by its opaque token, never by title or origin.
const importDialog = byId("import-dialog");
const importBody = byId("import-body");
const importAction = byId("import-action");
const importDismiss = byId("import-dismiss");
const importBatches = byId("import-batches");
const importItems = byId("import-items");
const importSelection = byId("import-selection");
const importPages = byId("import-pages");
const duplicate = byId("duplicate");
let importPending;

function importControls() {
    const denied = state.importsEnabled === false;
    for (const [id, text] of [["preview", labels.preview], ["import-history", labels.history]]) {
        byId(id).disabled = Boolean(temporary() || denied || importPending || favoritePending || favoritesDialog.open);
        label(byId(id), denied && !temporary() ? text + " · " + labels.policyDenied : text);
    }
}

function importScroll() {
    if (importDialog.open) importBody.tabIndex = importBody.scrollHeight > importBody.clientHeight ? 0 : -1;
}

function requestImport(kind, args = {}) {
    if (temporary() || importPending || favoritesDialog.open || favoritePending ||
        (state.importsEnabled === false && kind !== "cancel_import")) return;
    importPending = kind;
    importControls();
    if (importDialog.open) {
        byId("import-progress").textContent = labels.working;
        importDialog.querySelectorAll("button, input").forEach(control => control.disabled = true);
    } else {
        hidePanel(true);
        window.notice("working");
    }
    // Import jobs have their own one-use, revision-bound approvals.
    window.ipc.postMessage(JSON.stringify({ [kind]: args }));
}

const openPreview = () => requestImport("preview_import");
const openHistory = () => requestImport("import_history");
const closeImport = () => requestImport("cancel_import");
byId("preview").onclick = openPreview;
byId("import-history").onclick = openHistory;
importDialog.oncancel = event => {
    event.preventDefault();
    closeImport();
};

function counts(summary, ...keys) {
    return keys.map(key => {
        const n = summary[key];
        const units = labels.importUnits[key] || copy.en.importUnits[key];
        return n.toLocaleString(state.language) + " " + units[n === 1 ? 0 : 1];
    }).join(" · ");
}

function showCounts(s, preview) {
    byId("import-summary").hidden = false;
    byId("favorites-label").textContent = labels.favoritesLabel;
    byId("session-label").textContent = labels.sessionLabel;
    const favorites = byId("favorites-counts");
    const session = byId("session-counts");
    favorites.parentElement.hidden = !preview && !s.folders && !s.favorites;
    session.parentElement.hidden = !preview && !s.windows && !s.tabs;
    favorites.textContent = preview && !s.has_favorites ? labels.noFile
        : counts(s, "folders", "favorites") + (preview ? " · " + counts(s, "skipped") : "");
    session.textContent = preview && !s.has_session ? labels.noFile
        : counts(s, "windows", "tabs", "pinned", "groups");
    byId("session-coverage").textContent = preview && s.has_session ? counts(s, "labeled", "ambiguous") : "";
    if (preview && s.has_session) {
        byId("import-limits").hidden = false;
        byId("import-limits").textContent = labels.importLimits;
    }
}

function importPage(title, detail, action, confirm) {
    byId("import-title").textContent = title;
    byId("import-detail").textContent = detail;
    importAction.textContent = action;
    importAction.onclick = confirm;
}

function reviewImport(view) {
    const s = view.summary;
    showCounts(s, true);
    importDismiss.textContent = labels.cancel;
    if (!s.favorites && !s.folders && !s.windows) {
        importPage(labels.importTitle, labels.noItems, labels.importAction, null);
        importAction.disabled = true;
        return;
    }
    if (view.duplicate) {
        byId("import-repeat").hidden = false;
        byId("import-repeat").querySelector("span").textContent = labels.duplicate;
        importAction.disabled = true;
        duplicate.onchange = () => importAction.disabled = !duplicate.checked || Boolean(importPending);
    }
    importPage(labels.importTitle, labels.importDetail, view.duplicate ? labels.duplicateAction : labels.importAction, () => {
        if (!view.duplicate || duplicate.checked) {
            requestImport("apply_import", { token: view.token, duplicate: duplicate.checked });
        }
    });
}

function showHistory(view) {
    importPage(labels.history, view.batches.length ? labels.historyDetail : labels.historyEmpty, labels.refresh, openHistory);
    importBatches.hidden = !view.batches.length;
    for (const batch of view.batches) {
        const row = document.createElement("li");
        const title = document.createElement("strong");
        const detail = document.createElement("div");
        title.textContent = labels.batch(batch.number);
        detail.textContent = counts(batch.summary, "folders", "favorites", "windows", "tabs");
        row.append(title, detail);
        if (batch.undone) {
            const status = document.createElement("span");
            status.textContent = labels.undone;
            row.append(status);
        } else {
            const actions = document.createElement("div");
            const browse = button(labels.browse, () => requestImport("browse_import", { token: batch.token }), "browse");
            const undo = button(labels.undo, () => {
                if (!importPending) showImport({ kind: "undo", batch, history: view });
            }, "undo");
            label(browse, labels.browse + " · " + title.textContent);
            label(undo, labels.undo + " · " + title.textContent);
            actions.append(browse, undo);
            row.append(actions);
        }
        importBatches.append(row);
    }
}

function itemDetails(item) {
    // Keep untrusted copy isolated from the operation label and the site origin.
    const detail = document.createElement("div");
    const kind = document.createElement("span");
    const title = document.createElement("bdi");
    const site = document.createElement("bdi");
    kind.textContent = item.kind === "favorite" ? labels.favoriteItem : labels.tabItem;
    title.textContent = item.title || labels.untitled;
    site.dir = "ltr";
    site.textContent = item.origin;
    detail.append(kind, title, site);
    return detail;
}

function showItems(view) {
    const { items, previous, next, start, total, unavailable } = view;
    importPage(labels.batch(view.number), items.length ? labels.itemsDetail : labels.emptyCollection, labels.history, openHistory);
    if (unavailable) {
        byId("import-limits").hidden = false;
        byId("import-limits").textContent = labels.unavailableItems(unavailable);
    }
    importItems.hidden = !items.length;
    importItems.start = start || 1;
    importItems.setAttribute("aria-label", labels.itemPages);
    for (const [index, item] of items.entries()) {
        const row = document.createElement("li");
        const detail = itemDetails(item);
        detail.id = "item-" + index;
        const review = button(labels.reviewItem, () => {
            if (!importPending) showImport({ kind: "confirm", page: view, index });
        });
        review.setAttribute("aria-describedby", detail.id);
        row.append(detail, review);
        importItems.append(row);
    }
    if (!previous && !next) return;
    importPages.hidden = false;
    importPages.setAttribute("aria-label", labels.itemPages);
    byId("import-range").textContent = labels.range(start, start + items.length - 1, total);
    for (const [id, token] of [["previous", previous], ["next", next]]) {
        const control = byId("import-" + id);
        control.textContent = labels[id];
        control.disabled = !token;
        if (token) control.onclick = () => requestImport("page_import", { token });
    }
}

function confirmItem({ page, index }) {
    const item = page.items[index];
    importSelection.hidden = false;
    importSelection.append(itemDetails(item));
    importDismiss.textContent = labels.cancel;
    importDismiss.setAttribute("aria-describedby", "import-title import-detail import-selection");
    importDismiss.onclick = () => showImport(page, index);
    importPage(labels.openTitle, labels.openDetail, labels.openAction,
        () => requestImport("open_import", { token: item.token }));
}

function showImportError(code) {
    const title = ["conflict", "stale", "staleItem", "staleUndo", "uncertain"].includes(code) ? labels[code] : labels.importError;
    const retry = ["stale", "read", "selection", "format", "large", "limit", "favorites", "session", "private", "unsafe"];
    const detail = Object.hasOwn(copy.en.importErrors, code)
        ? labels.importErrors[code] || copy.en.importErrors[code] : labels.importErrors.uncertain;
    if (retry.includes(code)) importPage(title, detail, labels.chooseFiles, openPreview);
    else importPage(title, detail, labels.history, openHistory);
}

function showImport(view, returnTo) {
    // Drop old callbacks, including their tokens, on every transition.
    byId("import-progress").textContent = "";
    byId("import-summary").hidden = byId("import-limits").hidden = byId("import-repeat").hidden = true;
    for (const node of [importBatches, importItems, importSelection]) {
        node.replaceChildren();
        node.hidden = true;
    }
    importPages.hidden = true;
    byId("import-previous").onclick = byId("import-next").onclick = null;
    duplicate.checked = duplicate.disabled = importAction.disabled = importDismiss.disabled = false;
    duplicate.onchange = importAction.onclick = null;
    importDismiss.textContent = labels.close;
    importDismiss.onclick = closeImport;
    importDismiss.removeAttribute("aria-describedby");
    if (!view) {
        importDialog.close();
        byId("options").focus();
        return;
    }
    importDialog.dataset.view = view.kind;
    switch (view.kind) {
        case "preview": reviewImport(view); break;
        case "history": showHistory(view); break;
        case "items": showItems(view); break;
        case "confirm": confirmItem(view); break;
        case "opened": importPage(labels.opened, labels.openedDetail, labels.history, openHistory); break;
        case "undo": {
            const { batch, history } = view;
            showCounts(batch.summary, false);
            importDismiss.textContent = labels.keep;
            importDismiss.setAttribute("aria-describedby", "import-title import-detail");
            importDismiss.onclick = () => showImport(history, history.batches.indexOf(batch));
            importPage(labels.undoTitle(batch.number), labels.undoDetail, labels.undoAction,
                () => requestImport("undo_import", { token: batch.token }));
            break;
        }
        case "applied":
        case "undone": {
            const applied = view.kind === "applied";
            if (view.summary) showCounts(view.summary, false);
            importPage(applied ? labels.importSaved(view.number) : labels.importUndone(view.number),
                applied ? labels.savedDetail : labels.undoneDetail, labels.history, openHistory);
            break;
        }
        default: showImportError(view.error);
    }
    importBody.scrollTop = 0;
    if (!importDialog.open) importDialog.showModal();
    importScroll();
    if (returnTo !== undefined) {
        const control = view.kind === "items" ? importItems.children[returnTo].querySelector("button")
            : importBatches.children[returnTo].querySelector(".undo");
        control.focus();
    } else if (view.kind === "undo" || view.kind === "confirm") importDismiss.focus();
    else byId("import-title").focus();
}

window.renderImport = view => {
    if (byId("message").dataset.code === "working") byId("message").hidden = true;
    if (importPending === "undo_import" && view?.error === "stale") {
        view = { kind: "error", error: "staleUndo" };
    } else if (["browse_import", "page_import", "open_import"].includes(importPending) && view?.error === "stale") {
        view = { kind: "error", error: "staleItem" };
    } else if (importPending === "apply_import" && view?.error === "conflict") {
        view = { kind: "error", error: "uncertain" };
    }
    importPending = undefined;
    importControls();
    if (!temporary() && !favoritesDialog.open && !favoritePending && (!view || state.importsEnabled !== false)) showImport(view);
};

// Local favorites and imported copies have separate host authorities. The
// toolbar can identify a favorite, but never supplies a navigation address.
const favoritesButton = byId("favorites");
const favoritesDialog = byId("favorites-dialog");
const favoritesBody = byId("favorites-body");
const favoriteList = byId("favorite-list");
const favoriteStatus = byId("favorite-status");
const favoriteAdd = byId("favorite-add");
const favoriteClose = byId("favorites-close");
const favoriteEditor = byId("favorite-editor");
const favoriteTitle = byId("favorite-title");
const favoriteSelection = byId("favorite-selection");
address.setAttribute("aria-keyshortcuts", macOS ? "Meta+L F6" : "Control+L F6");
favoritesButton.setAttribute("aria-keyshortcuts", macOS ? "Meta+Shift+O" : "Control+Shift+O");
let favoriteView;
let favoritePending;
let favoriteEdit;

function favoriteControls() {
    favoritesButton.hidden = Boolean(temporary() || state.favoriteEnabled == null);
    favoritesButton.disabled = Boolean(!state.favoriteEnabled || needsRepair() || favoritePending);
    label(favoritesButton, labels.favorites);
    favoritesButton.title += !state.favoriteEnabled ? " · " + labels.policyDenied
        : (macOS ? " (⌘⇧O)" : " (Ctrl+Shift+O)") + " · " + labels.addFavorite + (macOS ? " (⌘D)" : " (Ctrl+D)");
    favoriteAdd.disabled = Boolean(favoritePending || !favoriteView?.canAdd || !state.canBookmark || favoriteView.error);
}

function favoriteScroll() {
    favoritesBody.tabIndex = favoriteEdit && favoritesBody.scrollHeight > favoritesBody.clientHeight ? 0 : -1;
}

function favoriteRequest(operation, message) {
    if (favoritePending) return;
    favoritePending = { operation, active: state.active, address: currentAddress(state) };
    if (favoritesDialog.open) {
        favoriteStatus.textContent = labels.working;
        favoritesDialog.querySelectorAll("button, input").forEach(control => control.disabled = true);
    }
    favoriteControls();
    importControls();
    raw(message);
}

function requestFavorites(bookmark = false) {
    if (favoritePending || importPending || importDialog.open || needsRepair()) return;
    if (temporary() || !state.favoriteEnabled) return window.notice("policyDenied");
    if (bookmark && !state.canBookmark) return window.notice("favoriteNeedsPage");
    hidePanel();
    byId("message").hidden = true;
    favoriteRequest(bookmark ? "bookmark" : "list", "favorites");
}

function changeFavorite(operation, id, title) {
    if (!favoritesDialog.open || !favoriteView || temporary() || !state.favoriteEnabled || needsRepair()) return;
    const favorite = { operation, revision: favoriteView.revision, id, title };
    favoriteRequest(operation, JSON.stringify({ favorite }));
}

favoritesButton.onclick = () => requestFavorites();
byId("favorite-refresh").onclick = () => requestFavorites();
favoriteAdd.onclick = () => changeFavorite("add");
byId("favorite-confirm").onclick = () => {
    if (favoriteEdit?.operation === "remove") changeFavorite("remove", favoriteEdit.entry.id);
};
favoriteEditor.onsubmit = event => {
    event.preventDefault();
    if (favoriteEdit?.operation !== "rename" || favoritePending) return;
    const title = favoriteTitle.value.trim();
    if (!title || [...title].length > 256 || /\p{Cc}/u.test(title)) {
        byId("favorite-validation").textContent = labels.favoriteValidation;
        favoriteTitle.setAttribute("aria-invalid", "true");
        favoriteTitle.focus();
        return;
    }
    changeFavorite("rename", favoriteEdit.entry.id, title);
};
function clearFavoriteError() {
    favoriteTitle.removeAttribute("aria-invalid");
    byId("favorite-validation").textContent = "";
}
favoriteTitle.oninput = clearFavoriteError;

function favoriteDetails(entry) {
    const details = document.createElement("div");
    const title = document.createElement("bdi");
    const url = document.createElement("bdi");
    title.textContent = title.title = entry.title || labels.untitled;
    url.dir = "ltr";
    url.textContent = url.title = entry.url;
    details.append(title, url);
    return details;
}

function favoriteRow(entry, index) {
    const row = document.createElement("li");
    const details = favoriteDetails(entry);
    details.id = "favorite-details-" + index;
    row.append(details);
    const action = (operation, text, icon) => {
        const control = button(text, () => {
            if (!control.isConnected || favoriteEdit || favoritePending) return;
            if (operation === "open") changeFavorite("open", entry.id);
            else showFavoriteEdit({ operation, entry, control });
        }, "favorite-" + operation);
        control.setAttribute("aria-describedby", details.id);
        if (icon) {
            label(control, text);
            control.replaceChildren(icon.cloneNode(true));
        }
        row.append(control);
    };
    action("open", labels.favoriteOpen);
    action("rename", labels.favoriteRename, byId("pencil").content);
    action("remove", labels.favoriteRemove, byId("window-forget").querySelector("svg"));
    return row;
}

function showFavoriteEdit(edit) {
    favoriteEdit = edit;
    const rename = edit?.operation === "rename";
    const remove = edit?.operation === "remove";
    clearFavoriteError();
    favoriteTitle.value = rename ? edit.entry.title : "";
    favoriteSelection.replaceChildren();
    if (edit) favoriteSelection.append(favoriteDetails(edit.entry));
    favoriteSelection.hidden = !edit;
    favoriteList.hidden = favoriteAdd.hidden = Boolean(edit);
    favoriteEditor.hidden = byId("favorite-save").hidden = !rename;
    byId("favorite-confirm").hidden = !remove;
    byId("favorites-title").textContent = rename ? labels.favoriteRename : remove ? labels.favoriteQuestion : labels.favorites;
    favoriteClose.textContent = edit ? labels.cancel : labels.close;
    favoriteClose.removeAttribute("aria-describedby");
    favoriteStatus.textContent = !edit && !state.canBookmark ? labels.favoriteNeedsPage : "";
    favoritesBody.scrollTop = 0;
    favoriteScroll();
    if (rename) {
        favoriteTitle.focus();
        favoriteTitle.select();
    } else if (remove) {
        favoriteClose.setAttribute("aria-describedby", "favorites-title favorite-selection");
        favoriteClose.focus();
    }
}

function dismissFavorites() {
    if (favoritePending) return;
    if (!favoriteEdit) return favoriteRequest("close", "favorites-close");
    const { control } = favoriteEdit;
    showFavoriteEdit();
    control.focus();
}
favoriteClose.onclick = dismissFavorites;
favoritesDialog.oncancel = event => {
    event.preventDefault();
    dismissFavorites();
};

window.renderFavorites = view => {
    const request = favoritePending;
    favoritePending = undefined;
    favoriteView = undefined;
    favoriteList.replaceChildren();
    showFavoriteEdit();
    favoritesDialog.querySelectorAll("button, input").forEach(control => control.disabled = false);
    if (!view || temporary() || !state.favoriteEnabled || needsRepair() || importDialog.open || importPending) {
        favoriteControls();
        if (favoritesDialog.open) {
            favoritesDialog.close();
            favoritesButton.focus();
        }
        importControls();
        return;
    }
    const bookmark = request?.operation === "bookmark";
    if (bookmark && (request.active !== state.active || request.address !== currentAddress(state))) {
        view = { ...view, error: "stale" };
    }
    favoriteView = view;
    const { error, entries } = view;
    const refresh = Boolean(error && !["invalid", "full", "denied"].includes(error));
    const blocked = refresh || error === "denied";
    byId("favorites-profile").textContent = labels.profile(state.profile);
    byId("favorites-empty").textContent = labels.favoritesEmpty;
    byId("favorites-empty").hidden = blocked || Boolean(entries.length);
    byId("favorite-refresh").hidden = !refresh;
    byId("favorite-refresh").textContent = labels.refresh;
    byId("favorite-name").textContent = labels.favoriteName;
    byId("favorite-save").textContent = labels.favoriteSave;
    byId("favorite-confirm").textContent = labels.confirm;
    favoriteAdd.querySelector("span").textContent = labels.addFavorite;
    favoriteList.hidden = blocked || !entries.length;
    if (!blocked) favoriteList.append(...entries.map(favoriteRow));
    if (!favoritesDialog.open) favoritesDialog.showModal();
    favoriteControls();
    importControls();
    byId("favorites-title").focus();
    if (error) {
        favoriteStatus.textContent = Object.hasOwn(copy.en.favoriteErrors, error)
            ? labels.favoriteErrors[error] || copy.en.favoriteErrors[error] : labels.favoriteErrors.unavailable;
    } else if (request?.operation === "add") favoriteStatus.textContent = labels.favoriteAdded;
    else if (request?.operation === "rename") favoriteStatus.textContent = labels.favoriteRenamed;
    else if (request?.operation === "remove") favoriteStatus.textContent = labels.favoriteRemoved;
    else if (bookmark && !favoriteAdd.disabled) changeFavorite("add");
    else if (bookmark) favoriteStatus.textContent = labels.favoriteNeedsPage;
};

const updatesCopy = {
    en: {
        help: "Help", about: "About Rustriva", version: "Version", check: "Check for updates",
        retry: "Try again", download: "Download update", save: "Save as…", reveal: "Show in folder",
        open: "Open installer", openDisk: "Open disk image", cancelDownload: "Cancel download",
        periodic: "Check for updates automatically",
        periodicDetail: "Checks use a small amount of data, including on metered networks. You choose when to download.",
        portable: "Portable copy. Automatic checks are available after installation.",
        progress: "Installer download progress",
        status: {
            idle: ["Updates"],
            checking: ["Checking for updates…"],
            current: ["Rustriva is up to date"],
            available: ["Update available", "Version {version} is ready to download."],
            downloading: ["Downloading update", "Rustriva will verify the installer after the download."],
            ready: ["Installer verified", "Open it with your system’s normal security checks. Quit Rustriva before applying the update."],
            saved: ["Installer saved", "Quit Rustriva, run the saved installer, then reopen Rustriva to use the new version."],
            "handed-off": ["Install the update", "Quit Rustriva before completing setup. Then reopen Rustriva from Start or Applications."],
            "open-error": ["Installer couldn’t be opened", "Check your system’s security message. You can show the verified file in its folder."],
            cancelling: ["Cancelling download…"],
            offline: ["Couldn’t reach the update service", "Check your internet connection and try again."],
            busy: ["Another update operation is in progress", "Try again in a moment."],
            untrusted: ["Update couldn’t be verified", "Rustriva blocked this update. Check for updates again to retry."],
            blocked: ["Updates unavailable", "This environment restricts update checks and downloads."],
            error: ["Update couldn’t be completed", "Try again to check for updates."],
            "save-error": ["Installer couldn’t be saved", "Choose another location and try saving the verified installer again."],
            "preference-error": ["Update setting couldn’t be saved", "Try changing the setting again."],
        },
    },
    it: {
        help: "Aiuto", about: "Informazioni su Rustriva", version: "Versione", check: "Controlla aggiornamenti",
        retry: "Riprova", download: "Scarica aggiornamento", save: "Salva con nome…", reveal: "Mostra nella cartella",
        open: "Apri installer", openDisk: "Apri immagine disco", cancelDownload: "Annulla download",
        periodic: "Controlla automaticamente gli aggiornamenti",
        periodicDetail: "Il controllo usa pochi dati, anche sulle connessioni a consumo. Decidi tu quando scaricare.",
        portable: "Copia portatile. I controlli automatici sono disponibili dopo l’installazione.",
        progress: "Avanzamento del download del programma di installazione",
        status: {
            idle: ["Aggiornamenti"],
            checking: ["Ricerca degli aggiornamenti…"],
            current: ["Rustriva è aggiornato"],
            available: ["Aggiornamento disponibile", "La versione {version} è pronta per il download."],
            downloading: ["Download dell’aggiornamento", "Al termine del download, Rustriva verificherà il programma di installazione."],
            ready: ["Programma di installazione verificato", "Aprilo con i controlli di sicurezza del sistema. Chiudi Rustriva prima di applicare l’aggiornamento."],
            saved: ["Programma di installazione salvato", "Chiudi Rustriva, avvia il programma salvato e poi riapri Rustriva per usare la nuova versione."],
            "handed-off": ["Installa l’aggiornamento", "Chiudi Rustriva prima di completare l’installazione. Poi riaprilo da Start o Applicazioni."],
            "open-error": ["Impossibile aprire il programma", "Controlla il messaggio di sicurezza del sistema. Puoi mostrare il file verificato nella sua cartella."],
            cancelling: ["Annullamento del download…"],
            offline: ["Servizio di aggiornamento irraggiungibile", "Controlla la connessione a Internet e riprova."],
            busy: ["Un’altra operazione di aggiornamento è in corso", "Riprova tra poco."],
            untrusted: ["Impossibile verificare l’aggiornamento", "Rustriva ha bloccato l’aggiornamento. Controlla di nuovo per riprovare."],
            blocked: ["Aggiornamenti non disponibili", "Questo ambiente limita il controllo e il download degli aggiornamenti."],
            error: ["Impossibile completare l’aggiornamento", "Riprova a controllare gli aggiornamenti."],
            "save-error": ["Impossibile salvare il programma di installazione", "Scegli un’altra cartella e prova a salvare di nuovo il programma verificato."],
            "preference-error": ["Impossibile salvare l’impostazione degli aggiornamenti", "Prova a cambiare di nuovo l’impostazione."],
        },
    },
};

const updatesDialog = byId("updates-dialog");
const updatesBody = byId("updates-body");
const updatesTitle = byId("updates-title");
const updatesPrimary = byId("updates-primary");
const updatesSave = byId("updates-save");
const updatesReveal = byId("updates-reveal");
const updatesPeriodic = byId("updates-periodic");
const updatesAvailable = () => Boolean(state?.regular) && !temporary() && !needsRepair();
const updatesLabels = () => updatesCopy[state.language] || updatesCopy.en;
let updatesView;
let updatesOrigin;

byId("help").onclick = () => {
    if (!updatesAvailable()) return;
    showPanel(byId("help-actions"), "options");
    byId("help").setAttribute("aria-expanded", "true");
    byId("about").focus();
};

function openUpdates(origin) {
    if (!updatesAvailable() || document.querySelector("dialog[open]") || favoritePending
        || importPending || window.desktopFeatureActive?.()) return;
    updatesOrigin = origin;
    raw("updates");
}

byId("about").onclick = () => openUpdates(byId("about"));
byId("updates-dismiss").onclick = () => raw("updates-close");
updatesSave.onclick = () => {
    if (updatesAvailable() && !updatesSave.hidden) raw("updates-save");
};
updatesReveal.onclick = () => {
    if (updatesAvailable() && !updatesReveal.hidden) raw("updates-show");
};
updatesDialog.oncancel = event => {
    event.preventDefault();
    raw("updates-close");
};
updatesPeriodic.onchange = () => {
    const enabled = updatesPeriodic.checked;
    updatesPeriodic.checked = Boolean(updatesView?.periodic);
    if (updatesAvailable() && updatesView?.installed && updatesView.status !== "blocked") {
        raw(enabled ? "updates-periodic-on" : "updates-periodic-off");
    }
};

function updateUpdatesScroll() {
    updatesBody.tabIndex = updatesBody.scrollHeight > updatesBody.clientHeight ? 0 : -1;
}

window.addEventListener("resize", () => {
    if (updatesDialog.open) updateUpdatesScroll();
});

window.renderUpdates = view => {
    if (!view || !updatesAvailable()) {
        updatesView = undefined;
        if (updatesDialog.open) {
            updatesDialog.close();
            const origin = updatesOrigin?.getClientRects().length ? updatesOrigin : byId("options");
            origin.focus();
        }
        updatesOrigin = undefined;
        return;
    }
    updatesView = view;
    const text = updatesLabels();
    const { installed, periodic, available, progress, file } = view;
    const status = Object.hasOwn(text.status, view.status) ? view.status : "error";
    const [title, detail = ""] = text.status[status];
    const statusText = byId("updates-status");
    const detailText = byId("updates-detail");
    const note = status === "available" && !available ? "" : detail.replace("{version}", () => available);
    const shownFile = ["ready", "saved", "save-error", "open-error", "handed-off"].includes(status) && file;
    const percentage = status === "downloading" && Number.isInteger(progress) ? Math.min(100, Math.max(0, progress)) : null;
    const active = document.activeElement;
    updatesTitle.textContent = text.about;
    byId("updates-version-label").textContent = text.version;
    byId("updates-version").textContent = view.version;
    byId("updates-channel").textContent = view.channel === "preview" ? "Developer Preview" : "";
    if (statusText.textContent !== title) statusText.textContent = title;
    if (detailText.textContent !== note) detailText.textContent = note;
    byId("updates-file").textContent = shownFile || "";
    byId("updates-file").hidden = !shownFile;
    byId("updates-transfer").hidden = percentage === null;
    if (percentage !== null) {
        const meter = byId("updates-progress");
        meter.setAttribute("aria-label", text.progress);
        meter.value = percentage;
        byId("updates-percent").textContent = new Intl.NumberFormat(state.language, { style: "percent" }).format(percentage / 100);
    }
    byId("updates-preference").hidden = !installed || status === "blocked";
    byId("updates-preference").querySelector("label span").textContent = text.periodic;
    byId("updates-periodic-detail").textContent = text.periodicDetail;
    updatesPeriodic.checked = Boolean(periodic);
    byId("updates-portable").hidden = Boolean(installed) || status === "blocked";
    byId("updates-portable").textContent = text.portable;
    const [action, caption, disabled] = {
        checking: ["updates-check", text.check, true],
        available: ["updates-download", text.download],
        downloading: ["updates-cancel", text.cancelDownload],
        cancelling: ["updates-cancel", text.cancelDownload, true],
        ready: ["updates-open", file?.endsWith(".dmg") ? text.openDisk : text.open],
        saved: ["updates-open", file?.endsWith(".dmg") ? text.openDisk : text.open],
        "open-error": ["updates-show", text.reveal],
        "handed-off": ["updates-show", text.reveal],
        "save-error": ["updates-save", text.save],
        idle: ["updates-check", text.check],
        current: ["updates-check", text.check],
    }[status] || ["updates-check", text.retry];
    updatesPrimary.hidden = status === "blocked";
    updatesSave.hidden = !["ready", "saved"].includes(status);
    updatesSave.textContent = text.save;
    updatesReveal.hidden = !["ready", "saved"].includes(status);
    updatesReveal.textContent = text.reveal;
    updatesPrimary.setAttribute("aria-disabled", String(Boolean(disabled)));
    updatesPrimary.textContent = caption;
    updatesPrimary.onclick = () => {
        if (!disabled && !updatesPrimary.hidden && updatesAvailable()) raw(action);
    };
    const dismiss = byId("updates-dismiss");
    dismiss.textContent = labels.close;
    if (!updatesDialog.open) updatesDialog.showModal();
    else if ([updatesPrimary, updatesSave, updatesReveal, updatesPeriodic].includes(active) && !active.getClientRects().length) dismiss.focus();
    updateUpdatesScroll();
};

function updatesKey(event) {
    if (event.isComposing || event.defaultPrevented) return;
    if (event.key === "Escape") {
        event.preventDefault();
        if (!event.repeat) raw("updates-close");
    } else if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
        // Wrap inside the toolbar WebView instead of releasing focus to a sibling view.
        const controls = [...updatesDialog.querySelectorAll("button, input, [tabindex='0']")]
            .filter(control => control.getClientRects().length);
        const first = controls[0];
        const last = controls.at(-1);
        if (document.activeElement === updatesTitle || document.activeElement === (event.shiftKey ? first : last)) {
            event.preventDefault();
            (event.shiftKey ? last : first).focus();
        }
    } else if (event.repeat && ["Enter", " "].includes(event.key)) event.preventDefault();
}

function tabTitle(tab) {
    return tab.title || (tab.address && new URL(tab.address).hostname) || labels.blank;
}

// The destination is the final index. A one-tab group can travel with its tab.
function canMove(from, to) {
    const tab = state.tabs[from];
    const target = state.tabs[to];
    if (!target || target.pinned !== tab.pinned) return false;
    if (tab.group === target.group) return true;
    if (tab.group != null && state.tabs.some(t => t.id !== tab.id && t.group === tab.group)) return false;
    return target.group == null || state.tabs[to + Math.sign(to - from)]?.group !== target.group;
}

function moveIndex(index, direction) {
    const tab = state.tabs[index];
    let to = index + direction;
    const next = state.tabs[to];
    if (next?.group != null && tab.group !== next.group) {
        while (state.tabs[to + direction]?.group === next.group) to += direction;
    }
    if (canMove(index, to)) return to;
}

function tabAction(command, args) {
    const id = panel.id;
    hidePanel(true);
    send(command, { id, ...args });
}

function labelTabTarget(tab, index) {
    const target = byId("target");
    target.textContent = labels.position(index + 1, state.tabs.length) + " · " + tabTitle(tab);
    target.title = target.textContent;
    panel.row.setAttribute("aria-label", labels.tabActions + " · " + target.textContent);
}

function tabActions(id, origin) {
    if (panel?.row === byId("tab-actions") && panel.id === id) return hidePanel(true);
    // Choose the latest snapshot data, even when the row survives a title change.
    const index = state.tabs.findIndex(t => t.id === id);
    const tab = state.tabs[index];
    const pick = byId("tab-" + id);
    if (!tab || !pick) return;
    showPanel(byId("tab-actions"), origin, id);
    labelTabTarget(tab, index);
    pick.closest(".tab").classList.add("target");
    if (id === state.active) bar.querySelector(".actions").setAttribute("aria-expanded", "true");
    for (const direction of [-1, 1]) {
        const move = byId(direction < 0 ? "move-left" : "move-right");
        const to = moveIndex(index, direction);
        move.disabled = to === undefined;
        move.onclick = () => tabAction("move_tab", { index: to });
    }
    const pin = byId("pin");
    pin.disabled = tab.group != null;
    pin.querySelector("span").textContent = tab.pinned ? labels.unpin : labels.pin;
    label(pin, pin.disabled ? labels.ungroupFirst : pin.textContent);
    pin.onclick = () => tabAction("set_pinned", { pinned: !tab.pinned });
    byId("new-group").hidden = tab.pinned || tab.group != null;
    byId("ungroup").hidden = tab.group == null;
    const assign = byId("assign");
    assign.replaceChildren(new Option(labels.assign, "", true, true));
    assign.options[0].disabled = true;
    for (const group of state.groups) {
        if (group.id !== tab.group) assign.add(new Option(group.name + " · " + labels[group.color], String(group.id)));
    }
    assign.hidden = tab.pinned || assign.length < 2;
    dailyTabActions();
    (pin.disabled ? byId("ungroup") : pin).focus();
}

function dailyTabActions() {
    const show = panel?.id === state.active && state.regular && typeof state.canReopenTab === "boolean";
    const duplicateTab = byId("daily-tab-duplicate");
    const reopenTab = byId("daily-tab-reopen");
    duplicateTab.hidden = reopenTab.hidden = !show;
    duplicateTab.textContent = labels.duplicateTab;
    reopenTab.textContent = labels.reopenTab;
    reopenTab.disabled = !state.canReopenTab;
    reopenTab.title = reopenTab.disabled ? labels.noClosedTab : labels.reopenTab;
}

byId("daily-tab-duplicate").onclick = () => {
    if (panel?.row !== byId("tab-actions") || panel.id !== state.active) return;
    hidePanel(true);
    raw("daily-tab-duplicate");
};
byId("daily-tab-reopen").onclick = () => window.browserShortcut("reopen");
byId("daily-tab-reopen").setAttribute("aria-keyshortcuts", macOS ? "Meta+Shift+T" : "Control+Shift+T");
byId("new-group").onclick = () => editName(panel.origin, "group_tab", panel.id);
byId("ungroup").onclick = () => tabAction("assign_group", { group: null });
byId("assign").onchange = event => tabAction("assign_group", { group: Number(event.target.value) });

function groupChip(group, visible) {
    const chip = document.createElement("div");
    chip.className = "group";
    chip.dataset.color = group.color;
    const id = group.id;
    const name = group.name + " · " + labels[group.color];
    const toggle = button(group.name, () => {
        hidePanel();
        toggle.focus();
        send("collapse_group", { id, collapsed: !group.collapsed });
    }, "toggle");
    toggle.id = "group-" + id;
    toggle.setAttribute("aria-expanded", String(!group.collapsed));
    toggle.disabled = !group.collapsed && !visible.some(tab => tab.group !== id);
    const action = group.collapsed ? labels.expand : toggle.disabled ? labels.keepOpen : labels.collapse;
    label(toggle, action + " · " + name);
    const edit = button("", () => editName(edit.id, "edit_group", id, group.name, group.color), "edit");
    edit.id = "edit-" + id;
    label(edit, labels.editGroup + " · " + name);
    edit.replaceChildren(byId("pencil").content.cloneNode(true));
    chip.oncontextmenu = event => { event.preventDefault(); edit.click(); };
    chip.append(toggle, edit);
    return chip;
}

// Use pointer capture so native file drops and WebView drag handlers never carry tab data.
let drag;
function endDrag() {
    bar.querySelector(".dragging")?.classList.remove("dragging");
    bar.querySelector("[data-drop]")?.removeAttribute("data-drop");
    drag = undefined;
}
bar.onpointerdown = event => {
    const handle = event.target.closest(".choose");
    if (handle && event.button === 0 && event.isPrimary) {
        handle.setPointerCapture(event.pointerId);
        const vertical = Boolean(state.desktop?.vertical);
        drag = { pointer: event.pointerId, vertical, position: vertical ? event.clientY : event.clientX,
            box: handle.closest(".tab") };
    }
};
bar.onpointermove = event => {
    if (drag?.pointer !== event.pointerId) return;
    const position = drag.vertical ? event.clientY : event.clientX;
    if (!drag.moved && Math.abs(position - drag.position) < 6) return;
    drag.moved = true;
    drag.box.classList.add("dragging");
    const from = Number(drag.box.dataset.index);
    const target = document.elementFromPoint(event.clientX, event.clientY)?.closest(".tab");
    bar.querySelector("[data-drop]")?.removeAttribute("data-drop");
    drag.index = undefined;
    if (!target || target === drag.box) return;
    const to = Number(target.dataset.index);
    if (!canMove(from, to)) return;
    target.dataset.drop = to < from ? "before" : "after";
    drag.index = to;
};
bar.onpointerup = event => {
    if (drag?.pointer !== event.pointerId) return;
    const { box, moved, index } = drag;
    endDrag();
    if (!moved) return;
    // A drag also generates a click on the captured button. Keep the prior selection.
    const suppress = e => e.stopPropagation();
    box.addEventListener("click", suppress, { capture: true, once: true });
    setTimeout(() => box.removeEventListener("click", suppress, true), 0);
    hidePanel();
    if (index !== undefined) send("move_tab", { id: state.tabs[Number(box.dataset.index)].id, index });
};
bar.onlostpointercapture = bar.onpointercancel = endDrag;

function visibleTabs() {
    const hidden = new Set(state.groups.filter(group => group.collapsed).map(group => group.id));
    return state.tabs.filter(tab => !hidden.has(tab.group));
}

function tabAccessibleName(tab, index, group, title) {
    let name = title + " · " + labels.position(index + 1, state.tabs.length);
    if (tab.pinned) name += " · " + labels.pinned;
    if (group) name += " · " + group.name;
    return name;
}

// Reuse existing rows only for titles in an unchanged layout and locale.
// Structural updates still run the complete projection, including drag cleanup.
function changedTabTitles(previous) {
    if (previous.length !== state.tabs.length) return null;
    const changed = [];
    for (const [index, tab] of state.tabs.entries()) {
        const old = previous[index];
        if (tab.id !== old.id || tab.address !== old.address || tab.pinned !== old.pinned
            || tab.group !== old.group) return null;
        if (tab.title !== old.title) changed.push(index);
    }
    return changed;
}

function updateTabTitles(indices) {
    let visibleChanged = false;
    for (const index of indices) {
        const tab = state.tabs[index];
        const group = state.groups.find(g => g.id === tab.group);
        if (group?.collapsed) continue;
        const pick = byId("tab-" + tab.id);
        const text = pick?.querySelector("span");
        const close = byId("close-" + tab.id);
        const actions = byId("actions-" + tab.id);
        if (!text || !close || (tab.id === state.active && !actions)) return tabList(false);
        const title = tabTitle(tab);
        const name = tabAccessibleName(tab, index, group, title);
        text.textContent = title;
        label(pick, name);
        label(close, state.labels[5] + " · " + name);
        if (actions) label(actions, labels.tabActions + " · " + name);
        if (panel?.id === tab.id && panel.row === byId("tab-actions")) labelTabTarget(tab, index);
        visibleChanged = true;
    }
    if (visibleChanged) updateOverflow();
}

function tabList(changed) {
    const x = bar.scrollLeft;
    const y = bar.scrollTop;
    const focusKey = !changed && bar.contains(document.activeElement) && document.activeElement.id;
    bar.setAttribute("aria-label", labels.tabs);
    bar.replaceChildren();
    endDrag();
    const visible = visibleTabs();
    for (const [index, tab] of state.tabs.entries()) {
        const group = state.groups.find(g => g.id === tab.group);
        if (group && state.tabs[index - 1]?.group !== tab.group) bar.append(groupChip(group, visible));
        if (group?.collapsed) continue;
        const title = tabTitle(tab);
        const name = tabAccessibleName(tab, index, group, title);
        const box = document.createElement("div");
        const selected = tab.id === state.active;
        box.className = selected ? "tab active" : "tab";
        box.dataset.index = index;
        if (group) box.dataset.color = group.color;
        const pick = button(title, () => {
            hidePanel();
            pick.focus();
            if (!selected) send("select_tab", { id: tab.id });
        }, "choose");
        label(pick, name);
        pick.setAttribute("aria-pressed", String(selected));
        if (tab.pinned) {
            box.classList.add("pinned");
            pick.prepend(byId("pin").querySelector("svg").cloneNode(true));
        }
        const close = button("×", () => {
            hidePanel();
            send("close_tab", { id: tab.id });
        }, "close");
        label(close, state.labels[5] + " · " + name);
        pick.tabIndex = close.tabIndex = selected ? 0 : -1;
        pick.id = "tab-" + tab.id;
        close.id = "close-" + tab.id;
        box.append(pick);
        if (selected) {
            const actions = button("", () => tabActions(tab.id, actions.id), "actions");
            actions.id = "actions-" + tab.id;
            actions.replaceChildren(document.querySelector(".picker svg").cloneNode(true));
            label(actions, labels.tabActions + " · " + name);
            actions.setAttribute("aria-controls", "tab-actions");
            actions.setAttribute("aria-expanded", String(panel?.id === tab.id && !byId("tab-actions").hidden));
            box.append(actions);
        }
        box.append(close);
        if (panel?.id === tab.id && !byId("tab-actions").hidden) box.classList.add("target");
        box.oncontextmenu = event => { event.preventDefault(); tabActions(tab.id, pick.id); };
        box.onauxclick = e => { if (e.button === 1) close.click(); };
        bar.append(box);
    }
    bar.scrollLeft = x;
    bar.scrollTop = y;
    if (focusKey) (byId(focusKey) || bar.querySelector(".active .choose")).focus();
    updateOverflow();
}

const scrollLeft = byId("scroll-left");
const scrollRight = byId("scroll-right");
function updateOverflow() {
    // Include the space taken by the arrows when deciding whether both can disappear.
    const extra = scrollLeft.hidden ? 0 : (scrollLeft.offsetWidth + 6) * 2;
    const overflow = bar.scrollWidth > bar.clientWidth + extra + 1;
    scrollLeft.hidden = scrollRight.hidden = !overflow;
    scrollLeft.disabled = bar.scrollLeft <= 1;
    scrollRight.disabled = bar.scrollLeft + bar.clientWidth >= bar.scrollWidth - 1;
}
scrollLeft.onclick = () => bar.scrollLeft -= bar.clientWidth * .8;
scrollRight.onclick = () => bar.scrollLeft += bar.clientWidth * .8;
bar.onscroll = updateOverflow;
bar.onwheel = event => {
    if (!event.deltaX && !event.ctrlKey && bar.scrollWidth > bar.clientWidth) {
        event.preventDefault();
        bar.scrollLeft += event.deltaY;
    }
};
function revealTab() {
    const focused = document.activeElement;
    const item = bar.contains(focused) ? focused.closest(".tab, .group") : bar.querySelector(".active");
    item?.scrollIntoView({ block: "nearest", inline: "nearest" });
}
window.addEventListener("resize", () => {
    importScroll();
    if (favoritesDialog.open) favoriteScroll();
    updateOverflow();
    revealTab();
});

function currentAddress(snapshot) {
    return snapshot?.tabs.find(t => t.id === snapshot.active)?.address || "";
}

function addressSearchEnabled() {
    return state?.daily?.regular && ["duckduckgo", "bing"].includes(state.daily.search);
}

function addressLabels(field) {
    const saved = !state.live && field.value && field.value === currentAddress(state);
    const toolbar = field === address;
    const name = toolbar ? labels.addressBar : labels.startAddress;
    label(field, saved ? name + ". " + labels.savedAddress : name);
    label(byId(toolbar ? "go" : "visit"), saved ? labels.resume : state.labels[3]);
}

window.render = next => {
    const prev = state;
    const changed = next.active !== prev?.active;
    const languageChanged = next.language !== prev?.language;
    const spacesChanged = JSON.stringify(prev?.spaces) !== JSON.stringify(next.spaces);
    const groupsChanged = JSON.stringify(prev?.groups) !== JSON.stringify(next.groups);
    const scopeChanged = prev?.space !== next.space || prev?.profile !== next.profile || prev?.windowId !== next.windowId;
    const orderChanged = prev?.tabs.some((tab, i) => tab.id !== next.tabs[i]?.id);
    const switchingTabs = changed && bar.contains(document.activeElement)
        && prev?.tabs.some(t => t.id === next.active);
    state = next;
    labels = { ...copy.en, ...copy[next.language] };
    document.documentElement.lang = state.language;
    if (changed || languageChanged || groupsChanged || spacesChanged || scopeChanged || orderChanged) hidePanel();
    if (changed || languageChanged || spacesChanged) workspaceList();
    byId("agent").hidden = !state.agent;
    const oldWidth = windowButton.offsetWidth;
    windowControls(prev);
    if (favoritesDialog.open || favoritePending) {
        if (temporary() || !state.favoriteEnabled || state.profile !== prev?.profile || state.windowId !== prev?.windowId) {
            window.renderFavorites(null);
        } else if (needsRepair()) {
            raw("favorites-close");
            window.renderFavorites(null);
        }
    }
    favoriteControls();
    importControls();
    if (temporary() && importDialog.open) showImport(null);
    byId("compact").setAttribute("aria-checked", String(state.compact));
    byId("compact").disabled = Boolean(state.compactManaged);
    label(byId("compact"), state.compactManaged ? labels.compact + " · " + labels.managed : labels.compact);
    bar.classList.toggle("compact", state.compact);
    if (!prev || changed || languageChanged || groupsChanged || scopeChanged || prev.labels[5] !== state.labels[5]) {
        tabList(changed);
    } else {
        const titles = changedTabTitles(prev.tabs);
        if (titles === null || (titles.length && drag)) tabList(false);
        else updateTabTitles(titles);
    }
    byId("back").disabled = !state.back;
    byId("forward").disabled = !state.forward;
    byId("reload").disabled = !state.live;
    byId("language").textContent = state.language.toUpperCase();
    document.querySelector("main").hidden = state.live;
    const previousAddress = currentAddress(prev);
    const location = currentAddress(state);
    for (const field of [address, start]) {
        field.placeholder = addressSearchEnabled() ? labels.daily.searchPlaceholder : labels.placeholder;
        if (changed || document.activeElement !== field || field.value === previousAddress) {
            field.value = location;
        }
        addressLabels(field);
    }
    if (languageChanged) {
        for (const id of ["language", "name", "cancel", "options", "assign"]) label(byId(id), labels[id]);
        for (const [i, id] of ["back", "forward", "reload"].entries()) label(byId(id), state.labels[i]);
        label(byId("add"), state.labels[4]);
        label(workspace, state.labels[7]);
        label(byId("move-left"), labels.moveLeft);
        label(byId("move-right"), labels.moveRight);
        label(scrollLeft, labels.scrollLeft);
        label(scrollRight, labels.scrollRight);
        byId("settings").setAttribute("aria-label", labels.options);
        byId("compact").firstElementChild.textContent = labels.compact;
        for (const [id, text] of [["preview", labels.preview], ["import-history", labels.history]]) {
            byId(id).querySelector("span").textContent = text;
        }
        byId("new-group").textContent = labels.newGroup;
        byId("ungroup").textContent = labels.ungroup;
        byId("confirm").textContent = labels.confirm;
    }
    if (changed || groupsChanged || prev?.compact !== state.compact || oldWidth !== windowButton.offsetWidth) {
        updateOverflow();
        revealTab();
    }
    window.renderDesktopFeatures?.(state);
    window.renderDailyShell?.(state, prev);
    if (panel?.row === byId("tab-actions")) dailyTabActions();
    byId("help").hidden = !updatesAvailable();
    if (languageChanged) {
        const text = updatesLabels();
        for (const id of ["help", "about"]) {
            label(byId(id), text[id]);
            byId(id).querySelector("span").textContent = text[id];
        }
        byId("help-actions").setAttribute("aria-label", text.help);
    }
    if (!updatesAvailable() && panel?.row === byId("help-actions")) hidePanel(true);
    if (updatesDialog.open || updatesOrigin) {
        if (!updatesAvailable() || scopeChanged) window.renderUpdates(null);
        else if (languageChanged && updatesView) window.renderUpdates(updatesView);
    }
    if (favoritesDialog.open || updatesDialog.open || window.dailySettingsActive?.()) return;
    if (needsRepair() && prev?.persistence !== state.persistence && !importDialog.open) {
        if (panel?.row !== byId("window-actions")) windowButton.click();
        byId("window-repair").focus();
    } else if (changed) {
        if (switchingTabs) bar.querySelector(".active .choose").focus();
        else if (!state.live) start.focus();
    }
};

window.notice = code => {
    const out = byId("message");
    out.dataset.code = code;
    out.textContent = labels[code] || labels.error;
    out.hidden = false;
    clearTimeout(clearMessage);
    clearMessage = setTimeout(() => { out.hidden = true; }, 2800);
    window.dailySettingsNotice?.(code);
};

function navigate(event) {
    event.preventDefault();
    const field = event.target.querySelector("input");
    const text = field.value.trim();
    if (/^rustriva:\/\/settings\/?$/i.test(text)) {
        if (!window.openDailySettings) return window.notice("error");
        field.value = currentAddress(state);
        addressLabels(field);
        window.openDailySettings(field);
        return;
    }
    if (/^rustriva:\/\/settings\/help\/?$/i.test(text)) {
        if (!updatesAvailable()) return window.notice("error");
        field.value = currentAddress(state);
        addressLabels(field);
        openUpdates(field);
        return;
    }
    if (addressSearchEnabled()
        && !/[\p{Cc}:/\\@]/u.test(text)
        && (/\S\s+\S/u.test(text) || (/^[\p{L}\p{M}\p{N}]+$/u.test(text) && !/^localhost$/i.test(text)))) {
        field.blur();
        send("navigate", { url: text });
        return;
    }
    if (!text || /\s/.test(text) || (/^[a-z][a-z0-9+.-]*:/i.test(text)
        && !/^https?:\/\//i.test(text) && !/^[\w.-]+:\d+(\/|$)/.test(text))) {
        window.notice("error");
        return;
    }
    field.blur();
    send("navigate", { url: /^https?:\/\//i.test(text) ? text : "https://" + text });
}
byId("location").onsubmit = byId("start").onsubmit = navigate;
for (const field of [address, start]) field.oninput = () => addressLabels(field);
byId("language").onclick = () => raw("language");
byId("save").onclick = () => { if (!temporary()) raw("save"); };
byId("add").onclick = () => send("new_tab");
for (const id of ["back", "forward", "reload"]) byId(id).onclick = () => send(id);

// The content view and the toolbar use the same commands and modal guards.
window.browserShortcut = command => {
    if (!state || needsRepair() || importDialog.open || importPending || favoritesDialog.open || favoritePending
        || updatesDialog.open || window.desktopFeatureActive?.() || window.dailySettingsActive?.()) return;
    switch (command) {
        case "address":
            hidePanel();
            address.focus();
            address.select();
            break;
        case "content":
            hidePanel();
            if (!state.live) start.focus();
            else if (!windowButton.hidden) raw("focus-content");
            break;
        case "new": hidePanel(); send("new_tab"); break;
        case "close": hidePanel(); send("close_tab", { id: state.active }); break;
        case "reopen":
            if (state.regular && state.canReopenTab) {
                hidePanel(true);
                raw("daily-tab-reopen");
            }
            break;
        case "reload": hidePanel(); if (state.live) send("reload"); break;
        case "favorite": requestFavorites(true); break;
        case "favorites": requestFavorites(); break;
        case "next":
        case "previous": {
            const tabs = visibleTabs();
            const index = tabs.findIndex(t => t.id === state.active);
            const step = command === "next" ? 1 : -1;
            if (tabs.length > 1) byId("tab-" + tabs[(index + step + tabs.length) % tabs.length].id).click();
            break;
        }
    }
};

function favoritesKey(event) {
    if (event.isComposing || event.defaultPrevented) return;
    if (event.key === "Escape") {
        event.preventDefault();
        if (!event.repeat) dismissFavorites();
    } else if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
        const controls = [...favoritesDialog.querySelectorAll("button:enabled, input:enabled, [tabindex='0']")]
            .filter(control => control.getClientRects().length);
        const first = controls[0];
        const last = controls.at(-1);
        if (favoritePending || document.activeElement === byId("favorites-title")
            || document.activeElement === (event.shiftKey ? first : last)) {
            event.preventDefault();
            (event.shiftKey ? last : first)?.focus();
        }
    } else if (event.repeat && ["Enter", " "].includes(event.key)) event.preventDefault();
}

document.addEventListener("keydown", event => {
    if (updatesDialog.open) return updatesKey(event);
    if (favoritesDialog.open) return favoritesKey(event);
    if (importDialog.open) {
        if (event.key === "Escape" && !event.isComposing) {
            event.preventDefault();
            if (!event.repeat) closeImport();
        } else if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) {
            // Wrap before the WebView can pass focus to another native child.
            const first = importBody.tabIndex === 0 ? importBody : importBody.querySelector("button")
                || (byId("import-repeat").hidden ? importDismiss : duplicate);
            const last = importAction.disabled ? importDismiss : importAction;
            if (importPending || document.activeElement === byId("import-title")
                || document.activeElement === (event.shiftKey ? first : last)) {
                event.preventDefault();
                if (!importPending) (event.shiftKey ? last : first).focus();
            }
        } else if (event.repeat && ["Enter", " "].includes(event.key)) event.preventDefault();
        return;
    }
    if (!state || event.defaultPrevented || event.isComposing || event.repeat || event.altKey) return;
    const plain = !event.ctrlKey && !event.metaKey && !event.shiftKey;
    if (plain && event.key === "Escape") {
        const field = document.activeElement;
        if (panel) cancelPanel();
        else if (field === address || field === start) {
            field.value = currentAddress(state);
            addressLabels(field);
        } else return;
        event.preventDefault();
        return;
    }
    if (needsRepair() || favoritePending || importPending) return;
    if (plain && event.key === "F6") {
        event.preventDefault();
        window.browserShortcut(document.activeElement === address ? "content" : "address");
        return;
    }
    if ((event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))
        && event.target.matches?.("#tabs .choose")) {
        event.preventDefault();
        tabActions(state.tabs[Number(event.target.closest(".tab").dataset.index)].id, event.target.id);
        return;
    }
    if (event.key === "Tab" && event.ctrlKey && !event.metaKey) {
        event.preventDefault();
        window.browserShortcut(event.shiftKey ? "previous" : "next");
        return;
    }
    if (plain && event.target.matches?.("#tabs .choose")) {
        const tabs = visibleTabs();
        const index = tabs.findIndex(t => t.id === state.active);
        const count = tabs.length;
        let next;
        switch (event.key) {
            case "ArrowLeft": next = (index + count - 1) % count; break;
            case "ArrowRight": next = (index + 1) % count; break;
            case "Home": next = 0; break;
            case "End": next = count - 1; break;
            default: return;
        }
        event.preventDefault();
        if (next !== index) byId("tab-" + tabs[next].id).click();
        return;
    }
    const primary = macOS ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    if (!primary) return;
    const key = event.key.toLowerCase();
    const command = event.shiftKey ? { o: "favorites", t: "reopen" }[key]
        : { l: "address", t: "new", w: "close", r: "reload", d: "favorite" }[key];
    if (!command) return;
    event.preventDefault();
    window.browserShortcut(command);
});
