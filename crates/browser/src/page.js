// Wry serializes the return value of this function call.
(args => {
    "use strict";
    const fail = error => ({ ok: false, error });
    try {
        const [origin, nonce, index, text] = args;
        const doc = document;
        const href = location.href;
        if (window !== top || origin === "null" || origin !== location.origin || origin !== window.origin || !nonce) {
            return fail("page unavailable");
        }

        const slot = Symbol.for("rustriva.mcp.snapshot");
        const excluded = 'script,style,noscript,template,object,iframe,canvas,svg,select,option,' +
            'datalist,output,[hidden],[inert],[aria-hidden="true" i],[contenteditable]';
        const fields = 'textarea,input,[role="textbox" i],[role="searchbox" i]';
        const clean = (s, limit) => s.slice(0, limit)
            .replace(/[\s\x00-\x1f\x7f-\x9f\u200b-\u200f\u202a-\u202e\u2066-\u2069\ud800-\udfff]+/gu, " ").trim();

        function visible(el) {
            if (!el.isConnected || el.getRootNode() !== doc || el.closest(excluded)) return false;
            if (!el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: true })) {
                return false;
            }
            const box = el.getBoundingClientRect();
            return box.width > 1 && box.height > 1 && box.right > 0 && box.bottom > 0;
        }

        // innerText can include option text, textarea defaults and editable content.
        function read(root, limit, budget) {
            const walk = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT);
            let result = "";
            while (budget-- > 0 && result.length < limit) {
                const node = walk.nextNode();
                if (!node) break;
                const parent = node.parentElement;
                if (parent.closest(fields) || !visible(parent)) continue;
                const style = getComputedStyle(parent);
                if (/^rgba\(.*,\s*0\)$/.test(style.color) || style.fontSize === "0px" ||
                    (style.webkitTextSecurity || "none") !== "none") continue;
                const part = clean(node.data, limit - result.length);
                if (part) result += (result ? " " : "") + part;
            }
            return clean(result, limit);
        }

        function describe(el) {
            if (!el.matches("a[href],button,input,textarea") || !(el instanceof HTMLElement) ||
                el.matches(":disabled") || el.closest('[aria-disabled="true" i]') ||
                el.parentElement?.closest(fields) || !visible(el) ||
                getComputedStyle(el).pointerEvents === "none") return null;

            let role;
            if (el instanceof HTMLAnchorElement) {
                if (!["http:", "https:"].includes(el.protocol)) return null;
                role = "link";
            } else if (el instanceof HTMLButtonElement) {
                role = "button";
            } else if (["checkbox", "radio"].includes(el.type)) {
                role = el.type;
            } else if (["text", "search", "textarea"].includes(el.type)) {
                role = el.type === "search" ? "searchbox" : "textbox";
            } else {
                return null;
            }

            const refs = el.getAttribute("aria-labelledby") || "";
            if (refs.length > 255 || el.labels?.length > 1) return null;
            const ids = refs.trim() ? refs.trim().split(/\s+/) : [];
            if (ids.length > 4) return null;
            const labels = ids.map(id => doc.getElementById(id));
            if (labels.some(label => !label || !visible(label))) return null;
            const linked = labels.map(label => read(label, 256, 64)).join(" ");
            const label = el.labels?.[0] ? read(el.labels[0], 256, 64) : "";
            const caption = role === "button" || role === "link" ? read(el, 256, 64) : "";
            const aria = el.getAttribute("aria-label") || "";
            const hints = [linked, aria, label, caption, el.placeholder, el.title, el.name, el.id];
            if (hints.some(s => s?.length > 255)) return null;
            const name = clean(linked || aria || label || caption || el.placeholder || el.title || "", 160);
            const editable = role === "searchbox" || role === "textbox";
            if (editable) {
                const sensitive = /pass|pwd|secret|token|apikey|otp|onetime|\bpin|pin(?:code|entry|\d|\b)|securitycode|authcode|verification|2fa|mfa|credit|card|ccnum|cv[cv]|csc|iban|ssn|username|login/i;
                if (el.readOnly || el.matches('[aria-readonly="true" i]') ||
                    !/^(text|search)?$/i.test(el.getAttribute("type") || "") ||
                    !/^(on|off)?$/i.test(el.getAttribute("autocomplete") || "") ||
                    !/^(text|search)?$/i.test(el.getAttribute("inputmode") || "") ||
                    (getComputedStyle(el).webkitTextSecurity || "none") !== "none" ||
                    hints.some(s => s && sensitive.test(s.normalize("NFKC").replace(/[\s_-]/g, "")))) return null;
            }
            // These private checks must never become part of the serialized control.
            const identity = [role, ...hints, refs, el.type, el.href, el.form, el.formAction, el.form?.action];
            return { el, role, name, editable, identity };
        }

        if (index === null) {
            // Returning to the original URL does not restore authority. Keep
            // one set of listeners per document, including a bfcache restore.
            const watching = Symbol.for("rustriva.mcp.watching");
            if (!Object.hasOwn(doc, watching)) {
                const retire = () => { delete doc[slot]; };
                for (const event of ["pagehide", "popstate", "hashchange"]) {
                    window.addEventListener(event, retire, true);
                }
                window.navigation?.addEventListener("currententrychange", retire);
                Object.defineProperty(doc, watching, {value: true});
            }
            delete doc[slot];
            if (!doc.body) return fail("page unavailable");
            const targets = [];
            const controls = [];
            const walk = doc.createTreeWalker(doc.body, NodeFilter.SHOW_ELEMENT);
            for (let i = 0; i < 8192 && controls.length < 60; ++i) {
                const el = walk.nextNode();
                if (!el) break;
                const target = describe(el);
                if (!target) continue;
                controls.push({ index: targets.length, role: target.role, name: target.name });
                targets.push(target);
            }
            const result = { ok: true, title: clean(doc.title, 256), text: read(doc.body, 6000, 8192), controls };
            // A single replaceable lookup, scoped to this document. Never re-index on action.
            Object.defineProperty(doc, slot, {
                configurable: true,
                value: (token, i) => token === nonce && document === doc && location.href === href &&
                    i < targets.length ? targets[i] : null
            });
            return result;
        }

        const saved = doc[slot]?.(nonce, index);
        const current = saved && describe(saved.el);
        if (!current || current.identity.some((v, i) => v !== saved.identity[i])) return fail("stale control");
        const el = current.el;
        if (text === null) {
            HTMLElement.prototype.click.call(el);
        } else {
            if (!current.editable) return fail("not editable");
            const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
            Object.getOwnPropertyDescriptor(proto, "value").set.call(el, text);
            el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
            el.dispatchEvent(new Event("change", { bubbles: true }));
        }
        return { ok: true };
    } catch {
        return fail("page unavailable");
    }
})
