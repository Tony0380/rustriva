"use strict";

const byId = id => document.getElementById(id);
const send = (kind, args) => window.ipc.postMessage(JSON.stringify(args ? { [kind]: args } : kind));
const raw = action => window.ipc.postMessage(action);
const address = byId("url");
const start = byId("address");
const workspace = byId("workspaces");
const creator = byId("creator");
const workspaceName = byId("name");
const bar = byId("tabs");
const macOS = navigator.platform.startsWith("Mac");
let state;
let labels;
let clearMessage;
let creatorTrigger;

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

function editWorkspace(trigger) {
    creatorTrigger = trigger.id;
    byId("location").hidden = true;
    creator.hidden = false;
    workspaceName.focus();
}

function clearNameError() {
    workspaceName.removeAttribute("aria-invalid");
    const message = byId("message");
    if (message.dataset.code === "missingName") message.hidden = true;
}

function hideCreator() {
    creator.hidden = true;
    byId("location").hidden = false;
    workspaceName.value = "";
    clearNameError();
}

function cancelWorkspace() {
    hideCreator();
    // The start-page button can be rebuilt after a locale switch.
    (state.live ? workspace : byId(creatorTrigger)).focus();
}

function workspaceList() {
    workspace.replaceChildren();
    byId("spaces").replaceChildren();
    for (const w of state.spaces) {
        const current = w.id === state.space;
        if (current) byId("space-name").textContent = w.name;
        workspace.add(new Option(w.name, String(w.id), false, current));
        const pick = button(w.name, () => send("select_workspace", { id: w.id }), current ? "current" : "");
        pick.setAttribute("aria-pressed", String(current));
        byId("spaces").append(pick);
    }
    const add = "+ " + state.labels[6];
    workspace.add(new Option(add, "new"));
    const create = button(add, event => editWorkspace(event.currentTarget));
    create.id = "new-workspace";
    byId("spaces").append(create);
}

function tabList(changed) {
    const x = bar.scrollLeft;
    const focusKey = !changed && bar.contains(document.activeElement) && document.activeElement.dataset.key;
    bar.setAttribute("role", "group");
    bar.setAttribute("aria-label", labels.tabs);
    bar.replaceChildren();
    for (const [index, tab] of state.tabs.entries()) {
        const title = tab.title || (tab.address && new URL(tab.address).hostname) || labels.blank;
        const name = title + " · " + labels.position(index + 1, state.tabs.length);
        const box = document.createElement("div");
        const selected = tab.id === state.active;
        box.className = selected ? "tab active" : "tab";
        const pick = button(title, () => {
            pick.focus();
            if (!selected) send("select_tab", { id: tab.id });
        }, "choose");
        pick.title = title;
        pick.setAttribute("aria-label", name);
        pick.setAttribute("aria-pressed", String(selected));
        const close = button("×", () => send("close_tab", { id: tab.id }), "close");
        label(close, state.labels[5] + " · " + name);
        pick.tabIndex = close.tabIndex = selected ? 0 : -1;
        pick.dataset.key = "tab-" + tab.id;
        close.dataset.key = "close-" + tab.id;
        box.append(pick, close);
        box.onauxclick = e => { if (e.button === 1) close.click(); };
        bar.append(box);
    }
    bar.scrollLeft = x;
    if (focusKey) {
        const retained = bar.querySelector('[data-key="' + focusKey + '"]');
        (retained || bar.querySelector(".active .choose")).focus();
    }
}

function currentAddress(snapshot) {
    return snapshot?.tabs.find(t => t.id === snapshot.active)?.address || "";
}

function addressLabels(field) {
    const saved = !state.live && field.value && field.value === currentAddress(state);
    const toolbar = field === address;
    const name = toolbar ? labels.addressBar : labels.startAddress;
    label(field, saved ? name + ". " + labels.savedAddress : name);
    label(byId(toolbar ? "go" : "visit"), saved ? labels.resume : state.labels[3]);
}

window.render = next => {
    const changed = next.active !== state?.active;
    const languageChanged = next.language !== state?.language;
    const prev = state;
    const switchingTabs = changed && bar.contains(document.activeElement)
        && prev?.tabs.some(t => t.id === next.active);
    state = next;
    labels = { ...copy.en, ...copy[next.language] };
    document.documentElement.lang = state.language;
    if (changed || languageChanged || JSON.stringify(prev?.spaces) !== JSON.stringify(state.spaces)) {
        workspaceList();
    }
    if (changed || languageChanged || JSON.stringify(prev?.tabs) !== JSON.stringify(state.tabs)) {
        tabList(changed);
    }
    byId("agent").hidden = !state.agent;
    byId("save").hidden = state.agent;
    byId("back").disabled = !state.back;
    byId("forward").disabled = !state.forward;
    byId("reload").disabled = !state.live;
    byId("language").textContent = state.language.toUpperCase();
    byId("create").textContent = labels.create;
    workspaceName.placeholder = labels.name;
    document.querySelector("main").hidden = state.live;
    const previousAddress = currentAddress(prev);
    const location = currentAddress(state);
    for (const field of [address, start]) {
        field.placeholder = labels.placeholder;
        if (changed || document.activeElement !== field || field.value === previousAddress) {
            field.value = location;
        }
        addressLabels(field);
    }
    for (const id of ["language", "save", "name", "cancel"]) label(byId(id), labels[id]);
    for (const [i, id] of ["back", "forward", "reload"].entries()) {
        label(byId(id), state.labels[i]);
    }
    label(byId("add"), state.labels[4]);
    label(workspace, state.labels[7]);
    creator.setAttribute("aria-label", state.labels[6]);
    if (changed) {
        hideCreator();
        bar.querySelector(".active").scrollIntoView({ block: "nearest", inline: "nearest" });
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
};

function navigate(event) {
    event.preventDefault();
    const field = event.target.querySelector("input");
    const text = field.value.trim();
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
creator.noValidate = true;
workspaceName.oninput = clearNameError;
creator.onsubmit = event => {
    event.preventDefault();
    const name = workspaceName.value.trim();
    if (!name) {
        workspaceName.setAttribute("aria-invalid", "true");
        workspaceName.focus();
        window.notice("missingName");
        return;
    }
    send("create_workspace", { name });
};
byId("cancel").onclick = cancelWorkspace;
workspace.onchange = () => {
    if (workspace.value === "new") {
        workspace.value = String(state.space);
        editWorkspace(workspace);
    } else send("select_workspace", { id: Number(workspace.value) });
};
byId("language").onclick = () => raw("language");
byId("save").onclick = () => raw("save");
byId("add").onclick = () => send("new_tab");
for (const id of ["back", "forward", "reload"]) byId(id).onclick = () => send(id);
document.addEventListener("keydown", event => {
    if (!state || event.defaultPrevented || event.isComposing || event.repeat || event.altKey) return;
    const plain = !event.ctrlKey && !event.metaKey && !event.shiftKey;
    if (plain && event.key === "Escape") {
        const field = document.activeElement;
        if (!creator.hidden) cancelWorkspace();
        else if (field === address || field === start) {
            field.value = currentAddress(state);
            addressLabels(field);
        } else return;
        event.preventDefault();
        return;
    }
    const cycle = event.key === "Tab" && event.ctrlKey && !event.metaKey;
    if (cycle || (plain && event.target.matches?.("#tabs .choose"))) {
        const index = state.tabs.findIndex(t => t.id === state.active);
        const count = state.tabs.length;
        const key = cycle ? (event.shiftKey ? "ArrowLeft" : "ArrowRight") : event.key;
        let next;
        switch (key) {
            case "ArrowLeft": next = (index + count - 1) % count; break;
            case "ArrowRight": next = (index + 1) % count; break;
            case "Home": next = 0; break;
            case "End": next = count - 1; break;
            default: return;
        }
        event.preventDefault();
        if (next !== index) bar.children[next].querySelector(".choose").click();
        return;
    }
    const primary = macOS ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    if (!primary || event.shiftKey) return;
    const key = event.key.toLowerCase();
    if (!["l", "t", "w", "r"].includes(key)) return;
    event.preventDefault();
    if (key === "l") { hideCreator(); address.focus(); address.select(); }
    if (key === "t") send("new_tab");
    if (key === "w") send("close_tab", { id: state.active });
    if (key === "r" && state.live) send("reload");
});
raw("ready");
