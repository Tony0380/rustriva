"use strict";

const cacheName = "rustriva-phase7";
const asset = new URL("cached.txt", self.location.href).href;

self.addEventListener("install", event => {
    event.waitUntil((async () => {
        const cache = await caches.open(cacheName);
        await cache.add(asset);
        await self.skipWaiting();
    })());
});

self.addEventListener("activate", event => {
    event.waitUntil(self.clients.claim());
});

self.addEventListener("fetch", event => {
    if (event.request.method === "GET" && event.request.url === asset) {
        event.respondWith((async () => (await caches.match(asset)) || Response.error())());
    }
});
