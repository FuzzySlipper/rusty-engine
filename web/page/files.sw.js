// The page's service worker. A product's UI names the images and fonts the
// product granted it by URL (`/__rusty/product/runtime/ui-images/<id>` and
// `ui-fonts/<id>`), which a desktop page's local host serves. Here no server
// has them: this answers those requests with the bytes the page's game
// worker holds, asked for through the page. Every other request goes to the
// network as it would.
const GRANTED = ['/__rusty/product/runtime/ui-images/', '/__rusty/product/runtime/ui-fonts/'];

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
// A page this does not control yet asks for it: one reloaded past its cache.
self.addEventListener('message', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('fetch', (event) => {
    const url = new URL(event.request.url);
    const route = url.origin === self.location.origin && GRANTED.find((path) => url.pathname.startsWith(path));
    if (route) event.respondWith(granted(event.clientId, url.pathname.slice(route.length)));
});

async function granted(page, id) {
    const client = await self.clients.get(page);
    const file = client && await new Promise((resolve) => {
        const { port1, port2 } = new MessageChannel();
        port1.onmessage = ({ data }) => resolve(data);
        client.postMessage({ rustyUiFile: id }, [port2]);
    });
    return file
        ? new Response(file.bytes, { headers: { 'content-type': file.type } })
        : new Response(null, { status: 404 });
}
