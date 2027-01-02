// sw.js — service worker do PWA Rustploy.
//
// Estratégia: cache-first para o "app shell" (HTML/CSS/JS/ícones — tudo
// versionado e imutável, ver crates/daemon/build.rs), rede sempre para
// `/api/*` (dado dinâmico, nunca deve ficar preso em cache). O nome do cache
// carrega o hash do build (`__CACHE_VERSION__`, substituído em build.rs) — a
// cada build com conteúdo novo, o cache antigo é descartado no `activate`.

const CACHE_NAME = "rustploy-webui-__CACHE_VERSION__";

const APP_SHELL = [
  "/",
  "/app.css",
  "/app.js",
  "/format.js",
  "/command_line.js",
  "/env_rows.js",
  "/directives.js",
  "/i18n.js",
  "/locales/en.js",
  "/locales/pt-BR.js",
  "/busy.js",
  "/notifications.js",
  "/wm.js",
  "/zip.js",
  "/recovery_kit.js",
  "/repo_picker.js",
  "/dependency_layout.js",
  "/service_graph.js",
  "/icons.js",
  "/net/api.js",
  "/net/sse.js",
  "/screens/login.js",
  "/screens/service_bundle.js",
  "/screens/job_env.js",
  "/screens/dashboard.js",
  "/screens/running.js",
  "/screens/projects.js",
  "/screens/project_detail.js",
  "/screens/new_service.js",
  "/screens/service_detail.js",
  "/screens/dependencies.js",
  "/screens/notifications.js",
  "/screens/reminder_form.js",
  "/screens/email_settings.js",
  "/manifest.webmanifest",
  "/icons/icon-192.png",
  "/icons/icon-512.png",
  "/icons/icon-512-maskable.png",
  "/icons/apple-touch-icon.png",
  "/icons/favicon.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    // `cache: "reload"` ignora o cache HTTP: os assets saem com `Cache-Control: immutable` por 1 ano
    // e as URLs não levam hash, então um `addAll` simples encheria o cache novo com os bytes
    // velhos que o navegador ainda guarda — e a atualização do daemon nunca apareceria.
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(APP_SHELL.map((url) => new Request(url, { cache: "reload" }))))
      .then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE_NAME).map((key) => caches.delete(key))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);

  // Dado dinâmico: nunca intercepta /api/* — sempre vai pra rede.
  if (url.pathname.startsWith("/api/")) return;
  if (event.request.method !== "GET") return;

  event.respondWith(
    caches.match(event.request).then((cached) => {
      if (cached) return cached;
      return fetch(event.request).then((networkResponse) => {
        // Só cacheia respostas do mesmo domínio, com sucesso — deixa o Alpine
        // CDN (cross-origin) fora do controle deste SW.
        if (networkResponse.ok && url.origin === self.location.origin) {
          const clone = networkResponse.clone();
          caches.open(CACHE_NAME).then((cache) => cache.put(event.request, clone));
        }
        return networkResponse;
      });
    })
  );
});

// Clique num aviso do navegador: traz a aba do Rustploy (ou abre uma) e diz a ela o que abrir.
self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    self.clients.matchAll({ type: "window" }).then(async (windows) => {
      const existing = windows[0];
      if (!existing) return self.clients.openWindow("/");
      existing.postMessage({ notificationId: event.notification.data?.id });
      return existing.focus();
    })
  );
});
