(() => {
    const root = document.querySelector("main article, article, main, [role=main]");
    const limit = 24000;
    const paragraphs = [];
    let remaining = limit;
    let visited = 0;
    if (root) {
        const nodes = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
        for (let node = nodes.nextNode(); node && visited < 300 && remaining > 0; node = nodes.nextNode()) {
            visited++;
            if (!node.matches("h1,h2,h3,h4,p,blockquote,pre,li") ||
                node.closest("form, input, textarea, select, [contenteditable], [hidden], [aria-hidden=true]")) continue;
            const text = node.innerText?.trim().slice(0, remaining);
            if (!text) continue;
            paragraphs.push(text);
            remaining -= text.length + 2;
        }
    }
    return { title: document.title.slice(0, 280), text: paragraphs.join("\n\n"),
        truncated: remaining <= 0 || visited >= 300 };
})()
