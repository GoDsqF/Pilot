// Navigations inside /sw-preload/ are answered with the navigation preload response; a redirected
// or missing one gives a page titled "preload-broken" (YouTube's app shell stays empty then).
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => {
  event.waitUntil(Promise.all([self.registration.navigationPreload.enable(), self.clients.claim()]));
});
self.addEventListener("fetch", (event) => {
  if (event.request.mode !== "navigate" || !event.request.url.includes("/page.html")) return;
  event.respondWith((async () => {
    let what;
    try {
      const preload = await event.preloadResponse;
      if (preload && preload.type === "basic" && preload.ok) return preload;
      what = preload ? preload.type + " " + preload.status : "none";
    } catch (error) {
      what = "error " + error;
    }
    return new Response("<title>preload-broken</title>" + what, { headers: { "content-type": "text/html" } });
  })());
});
