// The page's service worker. A product's UI names the images and fonts the
// product granted it by URL (`/__rusty/product/runtime/ui-images/<id>` and
// `ui-fonts/<id>`), and the Engine's options menu and video options panel
// each read and change theirs at one, which a desktop page's local host serves. Here no
// server has them: this answers those requests from the page's game worker,
// asked through the page. Every other request goes to the network as it
// would.
const GRANTED = ['/__rusty/product/runtime/ui-images/', '/__rusty/product/runtime/ui-fonts/'];
// Each with the page's call that answers it (`transport.mjs`).
const OPTIONS = {
    '/__rusty/product/runtime/player-options': 'playerOptions',
    '/__rusty/product/runtime/video-options': 'videoOptions',
};

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
// A page this does not control yet asks for it: one reloaded past its cache.
self.addEventListener('message', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('fetch', (event) => {
    const url = new URL(event.request.url);
    if (url.origin !== self.location.origin) return;
    if (url.pathname in OPTIONS) return event.respondWith(options(event, OPTIONS[url.pathname]));
    const route = GRANTED.find((path) => url.pathname.startsWith(path));
    if (route) event.respondWith(granted(event.clientId, url.pathname.slice(route.length)));
});

// Asks `page`, which answers once; undefined when it is gone.
async function ask(page, message) {
    const client = await self.clients.get(page);
    return client && new Promise((resolve) => {
        const { port1, port2 } = new MessageChannel();
        port1.onmessage = ({ data }) => resolve(data);
        client.postMessage(message, [port2]);
    });
}

// As the desktop host's route answers: the catalogue for a `GET`, and for
// a `POST` the catalogue after its change, or why that was not taken.
async function options({ clientId, request }, route) {
    const change = request.method === 'POST' ? await request.text() : undefined;
    const answer = await ask(clientId, { rustyOptions: { route, change } });
    const json = { 'content-type': 'application/json' };
    if (answer?.catalogue) return new Response(answer.catalogue, { headers: json });
    const error = { code: 'PRODUCT_HOST_OPTIONS', diagnostic: answer?.diagnostic ?? 'the page is gone' };
    return new Response(JSON.stringify({ accepted: false, error }), { status: 400, headers: json });
}

async function granted(page, id) {
    const file = await ask(page, { rustyUiFile: id });
    return file
        ? new Response(file.bytes, { headers: { 'content-type': file.type } })
        : new Response(null, { status: 404 });
}
