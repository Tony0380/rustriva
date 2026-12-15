import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createContext, runInContext } from "node:vm";

const source = name => readFileSync(new URL("../crates/browser/src/" + name, import.meta.url), "utf8");
const settings = source("daily-settings.js");
const labels = runInContext(source("labels.js") + "\ncopy", createContext());
const expected = {
    en: ["Settings", "Close", "Set up Rustriva", "Appearance"],
    it: ["Impostazioni", "Chiudi", "Configura Rustriva", "Aspetto"],
};

function toolbar() {
    const window = {};
    const copyNodes = ["title", "close", "setupTitle", "appearance"]
        .map(dailyCopy => ({ dataset: { dailyCopy }, textContent: "" }));
    const controls = new Map([
        ["daily-settings-title", copyNodes[0]],
        ["daily-settings", { textContent: "" }],
    ]);
    function byId(id) {
        if (!controls.has(id)) controls.set(id, { addEventListener() {}, contains: () => false });
        return controls.get(id);
    }

    const context = createContext({
        window, byId,
        document: {
            documentElement: { toggleAttribute() {} },
            querySelectorAll: selector => {
                assert.equal(selector, "[data-daily-copy]");
                return copyNodes;
            },
        },
        state: undefined,
        labels: undefined,
        temporary: () => false,
        needsRepair: () => false,
        currentAddress: () => "",
        label() {},
    });

    return {
        loadSettings: () => runInContext(settings, context),
        snapshot(language) {
            const previous = context.state;
            context.state = { language, daily: { regular: true, completed: false } };
            context.labels = labels[language];
            window.renderDailyShell?.(context.state, previous);
        },
        assertCopy(language) {
            assert.deepEqual(copyNodes.map(node => node.textContent), expected[language]);
            assert.equal(byId("daily-settings").textContent, expected[language][0]);
        },
    };
}

for (const start of ["en", "it"]) {
    for (const snapshotFirst of [false, true]) {
        const order = snapshotFirst ? "early" : "normal";
        test("settings copy from " + start + " with " + order + " snapshot", () => {
            const page = toolbar();
            if (snapshotFirst) page.snapshot(start);
            page.loadSettings();
            if (snapshotFirst) page.assertCopy(start);
            page.snapshot(start);
            page.assertCopy(start);
            const alternate = start === "en" ? "it" : "en";
            page.snapshot(alternate);
            page.assertCopy(alternate);
            page.snapshot(start);
            page.assertCopy(start);
        });
    }
}
