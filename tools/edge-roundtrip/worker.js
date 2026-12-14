// The launcher injects a fresh, random loopback prefix for every disposable profile.
"use strict";
const base = "__FIXTURE__";
const page = name => base + "/" + name;
const pause = () => new Promise(resolve => setTimeout(resolve, 50));
let stage = "startup";

function check(condition) {
    if (!condition) throw new Error("Fixture mismatch");
}

async function setup() {
    for (let i = 0; i < 80; ++i) {
        const tabs = await chrome.tabs.query({url: page("Setup")});
        if (tabs.length === 1 && !tabs[0].incognito && tabs[0].status === "complete")
            return tabs[0];
        await pause();
    }
    throw new Error("Missing launcher");
}

async function localData(start) {
    stage = "create";
    const bm = chrome.bookmarks;
    const folder = await bm.create({title: "Rustriva fixture"});
    const create = title => bm.create({parentId: folder.id, title, url: page("Portal")});
    const a = await create("First");
    const b = await create("Second");
    check(a.id !== b.id);
    const original = await bm.getChildren(folder.id);
    check(original.length === 2 && original[0].id === a.id && original[1].id === b.id &&
        original.every(node => node.url === page("Portal")));
    stage = "replacement";
    await bm.update(b.id, {title: "Changed", url: page("Lectures")});
    await bm.move(b.id, {parentId: folder.id, index: 0});
    const children = await bm.getChildren(folder.id);
    check(children.length === 2 && children[0].id === b.id && children[0].title === "Changed" &&
        children[0].url === page("Lectures") && children[1].id === a.id &&
        children[1].title === "First" && children[1].url === page("Portal"));
    await bm.remove(b.id);
    const survivor = await bm.getChildren(folder.id);
    check(survivor.length === 1 && survivor[0].id === a.id);
    await bm.remove(a.id);
    check((await bm.getChildren(folder.id)).length === 0);
    await bm.remove(folder.id);

    stage = "group";
    const add = () => chrome.tabs.create({windowId: start.windowId, active: false, url: page("Exercises")});
    const first = await add();
    const copy = await add();
    check(first.id !== copy.id && !first.incognito && !copy.incognito);
    const id = await chrome.tabs.group({tabIds: [first.id, copy.id]});
    await chrome.tabGroups.update(id, {title: "Example", color: "blue"});
    const group = await chrome.tabGroups.get(id);
    check(group.windowId === start.windowId && group.title === "Example" && group.color === "blue");
    for (let i = 0; i < 80; ++i) {
        const pair = await chrome.tabs.query({windowId: start.windowId, groupId: id});
        if (pair.length === 2 && pair.every(t => !t.incognito && t.status === "complete" &&
            t.url === page("Exercises")) && pair.some(t => t.id === first.id) &&
            pair.some(t => t.id === copy.id)) break;
        check(i !== 79);
        await pause();
    }
    await chrome.tabs.ungroup(copy.id);
    check((await chrome.tabs.get(copy.id)).groupId === chrome.tabGroups.TAB_GROUP_ID_NONE);
    await chrome.tabs.remove(copy.id);
    const remaining = await chrome.tabs.query({windowId: start.windowId, groupId: id});
    check(remaining.length === 1 && remaining[0].id === first.id);
    await chrome.tabs.remove(first.id);
    return {bookmarks: ["create", "duplicate", "edit", "move", "delete"],
        tabs: ["duplicate", "group", "rename", "ungroup", "close"], scope: "local"};
}

async function post(data) {
    const response = await fetch(page("result"), {method: "POST", body: JSON.stringify(data),
        redirect: "error", credentials: "omit"});
    check(response.ok);
}

chrome.runtime.onInstalled.addListener(({reason}) => {
    if (reason !== "install") return;
    (async () => {
        const start = await setup();
        const observed = await localData(start);
        stage = "result";
        await post(observed);
        if ((await chrome.tabs.get(start.id)).url === page("Setup")) await chrome.tabs.remove(start.id);
    })().catch(() => post({failed: stage}));
});
