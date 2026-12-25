// Takes a picture that Android shares to Houston, and nothing else: it answers no other request and keeps no page.
// src/point/shared.ts reads what it keeps.
const others = async (e) => { try { await e.addRoutes({ condition: { not: { requestMethod: 'POST' } }, source: 'network' }); } catch { /* the browser asks this worker first, and it stays out of the way */ } };
addEventListener('install', (e) => { skipWaiting(); e.waitUntil(others(e)); });
addEventListener('activate', (e) => e.waitUntil(clients.claim()));

async function keep(request) {
  const file = (await request.formData()).get('picture');
  if (!(file instanceof File) || !file.size) return;
  const headers = { 'content-type': file.type, 'x-name': encodeURIComponent(file.name), 'x-at': String(Date.now()) };
  await (await caches.open('houston-shared')).put('/shared/picture', new Response(file, { headers }));
}
addEventListener('fetch', (e) => {
  if (e.request.method !== 'POST' || new URL(e.request.url).pathname !== '/shared') return;
  e.respondWith(keep(e.request).catch(() => {}).then(() => Response.redirect('/?shared', 303)));
});
