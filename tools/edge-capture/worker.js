// Disposable Windows Edge fixture. The launcher injects a unique loopback base.
// Only the two fixture windows contribute metadata to the result.
"use strict";
const base = "__FIXTURE__";
const page = name => base + "/" + name;
const known = new Map(["Portal", "Lectures", "Exercises"].map(name => [page(name), name]));
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
let stage = "start";

function requireFact(ok) {
    if (!ok) throw new Error("Unexpected fixture state");
}

async function until(read) {
    for (let i = 0; i < 80; ++i) {
        const value = await read();
        if (value) return value;
        await delay(50);
    }
    throw new Error("Fixture timed out");
}

async function post(data) {
    const response = await fetch(page("result"), {
        method: "POST", body: JSON.stringify(data), credentials: "omit", redirect: "error"
    });
    requireFact(response.ok);
}

async function fixtureWindow(name) {
    const win = await chrome.windows.create({url: page(name), type: "normal", incognito: false});
    requireFact(Number.isInteger(win.id) && !win.incognito);
    const [tab] = await chrome.tabs.query({windowId: win.id});
    requireFact(tab && !tab.incognito);
    return {windowId: win.id, tabId: tab.id};
}

async function loaded(id, name) {
    await until(async () => {
        const tab = await chrome.tabs.get(id);
        return !tab.incognito && !tab.pendingUrl && tab.status === "complete" &&
            tab.url === page(name) && tab.title === name;
    });
}

async function readWindow(windowId) {
    const win = await chrome.windows.get(windowId);
    requireFact(!win.incognito && win.type === "normal");
    const tabs = (await chrome.tabs.query({windowId})).sort((a, b) => a.index - b.index);
    const groups = await chrome.tabGroups.query({windowId});
    return {
        id: windowId,
        tabs: tabs.map((t, i) => {
            requireFact(t.windowId === windowId && t.index === i && !t.incognito &&
                !t.pendingUrl && t.status === "complete" && known.has(t.url) &&
                known.get(t.url) === t.title);
            return {id: t.id, title: t.title, pinned: t.pinned, active: t.active,
                path: t.url.slice(base.length), group: t.groupId === -1 ? null : t.groupId};
        }),
        groups: groups.map(g => {
            requireFact(g.windowId === windowId && g.title === "Databases" && g.color === "blue");
            return {id: g.id, title: g.title, color: g.color, collapsed: g.collapsed};
        })
    };
}

function same(first, last) {
    return JSON.stringify(first) === JSON.stringify(last);
}

// Monitor edits while this one-shot worker is running. A different worker
// cannot resume this capture. The launcher fails if it receives no result.
function monitor(windowIds) {
    let generation = 0;
    const advance = id => { if (windowIds.includes(id)) ++generation; };
    chrome.tabs.onActivated.addListener(info => advance(info.windowId));
    chrome.tabs.onCreated.addListener(tab => advance(tab.windowId));
    chrome.tabs.onUpdated.addListener((_, changes, tab) => {
        if (["pinned", "groupId", "url", "title", "status"].some(k => k in changes))
            advance(tab.windowId);
    });
    chrome.tabs.onMoved.addListener((_, info) => advance(info.windowId));
    chrome.tabs.onRemoved.addListener((_, info) => advance(info.windowId));
    chrome.tabs.onDetached.addListener((_, info) => advance(info.oldWindowId));
    chrome.tabs.onAttached.addListener((_, info) => advance(info.newWindowId));
    // Replacement events carry no window ID. Conservatively invalidate all reads.
    chrome.tabs.onReplaced.addListener(() => ++generation);
    for (const event of ["onCreated", "onUpdated", "onMoved", "onRemoved"])
        chrome.tabGroups[event].addListener(group => advance(group.windowId));
    return async () => {
        const before = generation;
        const windows = await Promise.all(windowIds.map(readWindow));
        requireFact(before === generation);
        return {generation, windows};
    };
}

async function capture() {
    stage = "startup";
    const start = await until(async () => {
        const starts = await chrome.tabs.query({url: page("Setup")});
        if (starts.length === 1 && !starts[0].incognito && starts[0].status === "complete")
            return starts[0];
    });
    stage = "create";
    const a = await fixtureWindow("Portal");
    const b = await fixtureWindow("Portal");
    const archive = await fixtureWindow("Archive");
    await loaded(archive.tabId, "Archive");
    await chrome.tabs.remove(archive.tabId);
    await until(async () => !(await chrome.windows.getAll()).some(w => w.id === archive.windowId));

    stage = "group";
    await chrome.tabs.update(a.tabId, {pinned: true});
    const lesson = await chrome.tabs.create({windowId: a.windowId, url: page("Lectures")});
    const exercise = await chrome.tabs.create({windowId: a.windowId, url: page("Exercises")});
    const group = await chrome.tabs.group({tabIds: [lesson.id, exercise.id],
        createProperties: {windowId: a.windowId}});
    await chrome.tabGroups.update(group, {title: "Databases", color: "blue", collapsed: false});
    await chrome.tabs.update(lesson.id, {active: true});

    stage = "load";
    await Promise.all([loaded(a.tabId, "Portal"), loaded(b.tabId, "Portal"),
        loaded(lesson.id, "Lectures"), loaded(exercise.id, "Exercises")]);
    const read = monitor([a.windowId, b.windowId]);
    async function stable() {
        await delay(75);
        const first = await read();
        await delay(75);
        const last = await read();
        requireFact(same(first, last));
        return last;
    }

    stage = "first";
    const original = await stable();
    stage = "reversal";
    await chrome.tabs.update(a.tabId, {active: true});
    await chrome.tabs.update(lesson.id, {active: true});
    await delay(75);
    const restored = await read();
    requireFact(same(original.windows, restored.windows) && !same(original, restored));
    stage = "replacement";
    const replacement = await chrome.tabs.create({windowId: b.windowId, url: page("Portal")});
    await loaded(replacement.id, "Portal");
    await chrome.tabs.remove(b.tabId);
    await delay(75);
    const changed = await read();
    requireFact(!same(restored.windows, changed.windows) && replacement.id !== b.tabId);
    const retry = await stable();
    stage = "collapse";
    await chrome.tabs.update(a.tabId, {active: true});
    await chrome.tabGroups.update(group, {collapsed: true});
    const collapsed = await stable();
    stage = "result";
    await post({original, restored, retry, collapsed});

    // Only the synthetic tabs created by this trial are eligible for cleanup.
    for (const id of [replacement.id, exercise.id, lesson.id, a.tabId, start.id]) {
        const tab = await chrome.tabs.get(id);
        if (!tab.incognito && (known.has(tab.url) || tab.url === page("Setup")))
            await chrome.tabs.remove(id);
    }
}

chrome.runtime.onInstalled.addListener(({reason}) => {
    if (reason === "install") capture().catch(() => post({failed: stage}));
});
