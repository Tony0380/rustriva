// A disposable unpacked extension. The optional lifecycle run also withdraws
// the alarms permission at 0.1.1. Every launch has a distinct one-use path.
"use strict";
importScripts("config.js");
if (cefProbe) importScripts("challenge.js");
const {extension, runtime, scripting, storage, tabs, windows} = chrome;
const version = runtime.getManifest().version;
let started = false;
let run;
let check = "metadata";

function expect(ok) {
    if (!ok) throw new Error(check);
}

async function post(record) {
    const response = await fetch(origin + "/result/" + run, {
        method:"POST", credentials:"omit", redirect:"error",
        headers:{"Content-Type":"application/json"},
        body:JSON.stringify(record),
    });
    expect(response.ok);
}

async function fixtureTab() {
    for (let i = 0; i < 150; i++) {
        const all = await tabs.query({});
        if (all.length === 1 && all[0].status === "complete"
            && !all[0].pendingUrl && !all[0].incognito && all[0].active) {
            run = Object.keys(stages).find(key => all[0].url === origin + "/start/" + key);
            if (run) return all[0];
        }
        await new Promise(resolve => setTimeout(resolve, 50));
    }
    throw new Error(check);
}

async function alarmEvidence() {
    const declared = runtime.getManifest().permissions.includes("alarms");
    const granted = (await chrome.permissions.getAll()).permissions.includes("alarms");
    if (chrome.alarms === undefined) {
        return {declared, granted, operation:"unavailable"};
    }
    // An exposed but broken API is a failure, never proof of revocation.
    const name = "permission-control";
    expect(await chrome.alarms.get(name) === undefined);
    await chrome.alarms.create(name, {delayInMinutes:10});
    expect((await chrome.alarms.get(name))?.name === name);
    expect(await chrome.alarms.clear(name) === true);
    expect(await chrome.alarms.get(name) === undefined);
    return {declared, granted, operation:"created-cleared"};
}

async function verify() {
    check = "inventory";
    const tab = await fixtureTab();
    const launch = stages[run];
    const seed = launch === "seed";
    check = "metadata";
    expect(runtime.id === identity);
    expect(!extension.inIncognitoContext && !(await extension.isAllowedIncognitoAccess()));
    check = "storage";
    const saved = await storage.local.get("owner");
    const session = await storage.session.get("owner");
    expect(saved.owner === (seed ? undefined : marker) && session.owner === undefined);
    if (seed) await storage.local.set({owner:marker});
    await storage.session.set({owner:marker});
    expect((await storage.local.get("owner")).owner === marker);
    expect((await storage.session.get("owner")).owner === marker);

    check = "document";
    const [frame] = await scripting.executeScript({
        target:{tabId:tab.id},
        args:[tab.url, marker, seed],
        func:(url, value, write) => {
            if (location.href !== url || top !== window) return false;
            if (write) {
                if (localStorage.getItem("owner") !== null || document.cookie !== "") return false;
                localStorage.setItem("owner", value);
                document.cookie = "owner=" + value + "; Max-Age=3600; Path=/; SameSite=Strict";
            }
            return localStorage.getItem("owner") === value && document.cookie === "owner=" + value;
        },
    });
    expect(frame?.frameId === 0 && frame.result === true);
    const report = {launch, version, tab:tab.id, document:frame.documentId};
    if (testAlarms) {
        check = "alarms";
        report.alarm = await alarmEvidence();
    }
    check = "receipt";
    if (cefProbe) {
        await post({challenge:launch});
        const [id, doc, nonce] = await readChallenge(tab.id, tab.url);
        expect(id === tab.id && doc === frame.documentId);
        report.nonce = nonce;
    }
    await post(report);
    if (launch !== "interrupt" && !cefProbe) {
        check = "close";
        await windows.remove(tab.windowId);
    }
}

function start() {
    if (started) return;
    started = true;
    verify().catch(() => post({failed:check}).catch(() => {}));
}
runtime.onInstalled.addListener(start);
runtime.onStartup.addListener(start);
