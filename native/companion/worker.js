// Test-only MV3 companion. The harness writes config.js into a disposable copy.
"use strict";
importScripts("config.js");
const boot = crypto.randomUUID();
const {tabs, windows, alarms, storage, scripting} = chrome;
const combined = typeof cefProbe !== "undefined" && cefProbe;
if (combined) importScripts("challenge.js");
const page = origin + "/page";
let phase = "startup";
let sequence = 0;
let watermark = 0;
let suspended = false;
let omit = null;
const events = [];

function requireCheck(ok) {
    if (!ok) throw new Error(phase);
}

function record(kind, id) {
    const seq = ++sequence;
    events.push({seq, kind, id});
    requireCheck(events.length < 256);
    if (kind === "move" && omit === id) {
        omit = null; // Only the simulated consumer misses this native notification.
        return;
    }
    if (seq !== watermark + 1) suspended = true;
    if (!suspended) watermark = seq;
}
tabs.onCreated.addListener(tab => record("create", tab.id));
tabs.onMoved.addListener(id => record("move", id));
tabs.onActivated.addListener(info => record("activate", info.tabId));
tabs.onDetached.addListener(id => record("detach", id));
tabs.onAttached.addListener(id => record("attach", id));
tabs.onRemoved.addListener(id => record("remove", id));

async function report(status, proof = {}) {
    const response = await fetch(origin + "/result/" + run, {
        method: "POST", redirect: "error", credentials: "omit",
        headers: {"Content-Type": "application/json"},
        body: JSON.stringify({status, phase, proof}),
    });
    requireCheck(response.ok);
}

function wait(ms) {
    return new Promise(resolve => setTimeout(resolve, ms));
}

async function until(test) {
    for (let i = 0; i < 100; ++i) {
        if (await test()) return;
        await wait(50);
    }
    throw new Error(phase);
}

async function ready(id) {
    await until(async () => {
        const tab = await tabs.get(id);
        return !tab.incognito && tab.status === "complete" && tab.url === page && !tab.pendingUrl;
    });
}

async function snapshot(windowIds) {
    // Match by browser-issued IDs, never by URL, title or enumeration position.
    const all = await windows.getAll({populate: true, windowTypes: ["normal"]});
    requireCheck(all.length === windowIds.length && all.every(w => !w.incognito));
    return windowIds.map(id => {
        const list = all.find(w => w.id === id).tabs.sort((a, b) => a.index - b.index);
        requireCheck(list.filter(t => t.active).length === 1);
        return list.map((t, i) => {
            requireCheck(t.index === i && t.windowId === id && !t.incognito);
            requireCheck(t.status === "complete" && t.url === page && !t.pendingUrl);
            return [t.id, t.active, t.pinned, t.groupId];
        });
    });
}

async function reconcile(ids, expected) {
    const baseline = sequence;
    const first = await snapshot(ids);
    const second = await snapshot(ids);
    requireCheck(sequence === baseline && JSON.stringify(first) === JSON.stringify(second));
    requireCheck(JSON.stringify(second) === JSON.stringify(expected));
    if (combined) {
        const rows = second.flatMap((list, i) => list.map(([id, active, pin, group]) =>
            [ids[i], id, Number(active), Number(pin), group]));
        const worker = boot.replaceAll("-", "");
        await report("challenge", {worker});
        const claims = await Promise.all(rows.map(row => readChallenge(row[1], page)));
        requireCheck(JSON.stringify(await snapshot(ids)) === JSON.stringify(second));
        requireCheck(sequence === baseline);
        await report("inventory", {rows, claims, worker});
        requireCheck(sequence === baseline);
    }
    watermark = baseline;
    suspended = false;
}

// An isolated world checks only our fixture's own field and same-URL history entry.
async function state(id, label, initialize = false) {
    await ready(id);
    const [frame] = await scripting.executeScript({
        target: {tabId: id},
        args: [page, label, initialize],
        func: (url, name, write) => {
            if (location.href !== url || top !== window) return false;
            const input = document.getElementById("sample");
            if (write) {
                input.value = name;
                history.pushState({name}, "", url);
            }
            return input.value === name && history.state?.name === name;
        },
    });
    requireCheck(frame?.result === true && frame.frameId === 0 && !!frame.documentId);
    return frame.documentId;
}

async function rejectOldDocument(id, documentId) {
    let rejected = false;
    try {
        const frames = await scripting.executeScript({
            target:{tabId:id, documentIds:[documentId]}, func:() => true,
        });
        rejected = frames.length === 0;
    } catch {
        rejected = true;
    }
    requireCheck(rejected);
}

const tab = (id, active = false, pinned = false, group = -1) => [id, active, pinned, group];
const seen = (kind, id) => events.some(e => e.id === id && e.kind === kind);

async function start() {
    if (combined) {
        // A CEF Views window presents as a popup. Ask Chromium for a real
        // normal window and retire only our validated, single bootstrap tab.
        const marker = origin + "/start/" + run;
        const isMarker = (w, type) => w.type === type && !w.incognito && w.tabs.length === 1
            && w.tabs[0].url === marker && w.tabs[0].status === "complete";
        let popup;
        await until(async () => {
            const open = await windows.getAll({populate:true});
            [popup] = open;
            return open.length === 1 && isMarker(popup, "popup");
        });
        const strip = await windows.create({type:"normal", url:marker, focused:false});
        await until(async () => isMarker(await windows.get(strip.id, {populate:true}), "normal"));
        requireCheck(strip.id !== popup.id && isMarker(await windows.get(popup.id, {populate:true}), "popup"));
        await windows.remove(popup.id);
    }
    await until(async () => {
        const open = await windows.getAll({populate:true});
        return open.length === 1 && open[0].type === "normal" && !open[0].incognito
            && open[0].tabs.length === 1 && open[0].tabs[0].url === origin + "/start/" + run;
    });
    const startup = await tabs.query({});
    requireCheck(startup.length === 1 && !startup[0].incognito
        && startup[0].url === origin + "/start/" + run);
    const [original] = startup;
    const left = original.windowId;
    const a = original.id;
    phase = "duplicate";
    await tabs.update(a, {url:page});
    await ready(a);
    if (combined) {
        // The native probe only answers after canceling the close.
        await reconcile([left], [[tab(a,true)]]);
    }
    const b = (await tabs.duplicate(a)).id;
    requireCheck(a !== b);
    if (combined) {
        await tabs.update(b, {active:true});
    }
    await ready(b);
    await tabs.update(a, {active:true});
    await until(() => seen("create", b));
    await reconcile([left], [[tab(a,true), tab(b)]]);
    const docA = await state(a, "first", true);
    const docB = await state(b, "second", true);
    requireCheck(docA !== docB);

    phase = "gap";
    // CEF initiates a strip edit outside the worker. The standalone control
    // issues the equivalent move through the extension API.
    omit = combined ? a : b;
    if (combined) await report("reorder");
    else await tabs.move(b, {windowId:left,index:0});
    await until(() => omit === null);
    // This independent native change delivers the event after the omitted move.
    await tabs.update(b, {active:true});
    await until(() => suspended);
    requireCheck(sequence > watermark + 1);
    const gap = sequence - watermark;
    await reconcile([left], [[tab(b,true), tab(a)]]);
    requireCheck(!suspended && sequence === watermark);
    const recovered = watermark;
    await tabs.update(a,{active:true});
    await until(() => !suspended && sequence > recovered && sequence === watermark);
    await reconcile([left], [[tab(b), tab(a,true)]]);

    phase = "group";
    const group = await tabs.group({tabIds:[b,a]});
    requireCheck(Number.isInteger(group) && group >= 0);
    await reconcile([left], [[tab(b,false,false,group), tab(a,true,false,group)]]);
    await tabs.ungroup([b,a]);

    phase = "transfer";
    const second = await windows.create({url:page, type:"normal", focused:false});
    const right = second.id;
    const [anchor] = await tabs.query({windowId:right});
    const c = anchor.id;
    await ready(c);
    requireCheck(left !== right && new Set([a,b,c]).size === 3);
    await tabs.update(c,{pinned:true});
    if (combined) await reconcile([left,right], [[tab(b),tab(a,true)], [tab(c,true,true)]]);
    await tabs.move(b, {windowId:right, index:1});
    await until(() => seen("detach",b) && seen("attach",b));
    await tabs.update(b,{active:true});
    const expected = [[tab(a,true)], [tab(c,false,true),tab(b,true)]];
    await reconcile([left,right],expected);
    requireCheck(await state(b,"second") === docB && await state(a,"first") === docA);

    phase = "sleep";
    await storage.session.set({checkpoint:{
        boot, a, b, c, left, right, expected, docA, docB, gap, watermark,
    }});
    await alarms.create("reconcile", {when:Date.now()+45000});
    await report("waiting");
}

async function resume() {
    phase = "restart";
    const {checkpoint} = await storage.session.get("checkpoint");
    const {a,b,c,left,right,expected,docA,docB,gap} = checkpoint;
    requireCheck(boot !== checkpoint.boot && events.length === 0);
    suspended = true;
    await reconcile([left,right], expected);
    requireCheck(await state(a,"first") === docA && await state(b,"second") === docB);

    phase = "close";
    await tabs.remove(b);
    await until(() => seen("remove",b));
    await reconcile([left,right], [[tab(a,true)], [tab(c,true,true)]]);
    requireCheck(await state(a,"first") === docA);
    if (combined) {
        phase = "replace";
        const d = (await tabs.create({windowId:right, index:1, url:page, active:true})).id;
        requireCheck(![a,b,c].includes(d));
        await ready(d);
        const replaced = [[tab(a,true)], [tab(c,false,true),tab(d,true)]];
        const old = await state(d,"replacement",true);
        await rejectOldDocument(d, docB);
        await reconcile([left,right], replaced);

        phase = "reload";
        const loaded = new Promise(resolve => {
            const listener = (id, info) => {
                if (id === d && info.status === "complete") {
                    tabs.onUpdated.removeListener(listener);
                    resolve();
                }
            };
            tabs.onUpdated.addListener(listener);
        });
        await tabs.reload(d);
        await loaded;
        await rejectOldDocument(d, old);
        requireCheck(await state(d,"new document",true) !== old);
        await reconcile([left,right], replaced);
        requireCheck(await state(a,"first") === docA);
    }
    await storage.session.remove("checkpoint");
    phase = "verified";
    await report("pass", {
        sameWindow:true, duplicateUrl:true, order:true, selection:true,
        oneOmittedMove:gap >= 2, recovered:true, grouped:true, pinned:true,
        transferred:true, documentState:true, restarted:true, retired:true,
        before:checkpoint.watermark, after:watermark,
    });
    await windows.remove(right);
    await windows.remove(left);
}

function failure() {
    return report("fail").catch(() => {});
}

chrome.runtime.onInstalled.addListener(info => {
    if (info.reason === "install") start().catch(failure);
});
alarms.onAlarm.addListener(alarm => {
    if (alarm.name === "reconcile") resume().catch(failure);
});
