"use strict";

const byId = id => document.getElementById(id);
const send = (kind, args) => window.ipc.postMessage(JSON.stringify(args ? { [kind]: args } : kind));
const raw = action => window.ipc.postMessage(action);
const address = byId("url");
const start = byId("address");
const workspace = byId("workspaces");
let state;
let labels;
let clearMessage;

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

function editWorkspace(edit) {
    byId("location").hidden = edit;
    byId("creator").hidden = !edit;
    if (edit) {
        byId("name").value = "";
        byId("name").focus();
    }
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
    byId("spaces").append(button(add, () => editWorkspace(true)));
}

function tabList() {
    const bar = byId("tabs");
    const x = bar.scrollLeft;
    const active = document.activeElement?.dataset.key;
    bar.replaceChildren();
    for (const tab of state.tabs) {
        const title = tab.title || (tab.address && new URL(tab.address).hostname) || labels.blank;
        const box = document.createElement("div");
        const selected = tab.id === state.active;
        box.className = selected ? "tab active" : "tab";
        const pick = button(title, () => send("select_tab", { id: tab.id }), "choose");
        label(pick, title);
        pick.setAttribute("aria-pressed", String(selected));
        const close = button("×", () => send("close_tab", { id: tab.id }), "close");
        label(close, state.labels[5] + " · " + title);
        pick.dataset.key = "tab-" + tab.id;
        close.dataset.key = "close-" + tab.id;
        box.append(pick, close);
        box.onauxclick = e => { if (e.button === 1) close.click(); };
        bar.append(box);
    }
    bar.scrollLeft = x;
    if (active) bar.querySelector('[data-key="' + active + '"]')?.focus();
}

window.render = next => {
    const changed = next.active !== state?.active;
    const languageChanged = next.language !== state?.language;
    const prev = state;
    state = next;
    labels = copy[next.language] || copy.en;
    document.documentElement.lang = state.language;
    const tab = state.tabs.find(t => t.id === state.active);
    const saved = !state.live && tab.address;
    if (changed || languageChanged || JSON.stringify(prev?.spaces) !== JSON.stringify(state.spaces)) {
        workspaceList();
    }
    if (changed || languageChanged || JSON.stringify(prev?.tabs) !== JSON.stringify(state.tabs)) {
        tabList();
    }
    byId("agent").hidden = !state.agent;
    byId("save").hidden = state.agent;
    byId("back").disabled = !state.back;
    byId("forward").disabled = !state.forward;
    byId("reload").disabled = !state.live;
    byId("language").textContent = state.language.toUpperCase();
    byId("create").textContent = labels.create;
    byId("name").placeholder = labels.name;
    document.querySelector("main").hidden = state.live;
    for (const field of [address, start]) {
        label(field, labels.placeholder);
        field.placeholder = labels.placeholder;
        if (changed || document.activeElement !== field) field.value = tab.address || "";
    }
    for (const id of ["language", "save", "name", "cancel"]) label(byId(id), labels[id]);
    for (const [i,id] of ["back", "forward", "reload", "go", "add"].entries()) {
        label(byId(id), state.labels[i]);
    }
    label(workspace, state.labels[7]);
    label(byId("visit"), saved ? labels.resume : state.labels[3]);
    if (changed) {
        editWorkspace(false);
        byId("tabs").querySelector(".active")?.scrollIntoView({ block:"nearest", inline:"nearest" });
        if (!state.live) start.focus();
    }
};

window.notice = code => {
    const out = byId("message");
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
byId("creator").onsubmit = event => {
    event.preventDefault();
    send("create_workspace", { name: byId("name").value });
};
byId("cancel").onclick = () => editWorkspace(false);
workspace.onchange = () => {
    if (workspace.value === "new") {
        workspace.value = String(state.space);
        editWorkspace(true);
    } else send("select_workspace", { id: Number(workspace.value) });
};
byId("language").onclick = () => raw("language");
byId("save").onclick = () => raw("save");
byId("add").onclick = () => send("new_tab");
for (const id of ["back", "forward", "reload"]) byId(id).onclick = () => send(id);
document.addEventListener("keydown", event => {
    if (event.isComposing || event.repeat) return;
    if (event.key === "Escape") {
        editWorkspace(false);
        address.value = state.tabs.find(t => t.id === state.active).address || "";
    }
    if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return;
    const key = event.key.toLowerCase();
    if (!["l", "t", "w", "r"].includes(key)) return;
    event.preventDefault();
    if (key === "l") { editWorkspace(false); address.focus(); address.select(); }
    if (key === "t") send("new_tab");
    if (key === "w") send("close_tab", { id: state.active });
    if (key === "r" && state.live) send("reload");
});
raw("ready");
