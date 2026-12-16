// Injected into every Screen Ping page before its own scripts.
// Recreates the Electron preload API (desktop/main/preload.ts) on top of
// Tauri, so desktop/renderer runs unchanged.
(() => {
  if (window.electronAPI) return;

  const T = () => window.__TAURI__;
  const toError = (e) => new Error(typeof e === "string" ? e : (e && e.message) || String(e));
  const invoke = (channel, payload) =>
    T().core.invoke("ipc_invoke", { channel, payload: payload === undefined ? null : payload }).catch((e) => {
      throw toError(e);
    });
  const send = (channel, payload) => {
    const go = () =>
      T().core.invoke("ipc_send", { channel, payload: payload === undefined ? null : payload }).catch(() => {});
    if (T()) go();
    else window.addEventListener("DOMContentLoaded", go, { once: true });
  };
  // Events are targeted at this window only. Returns an unsubscribe function.
  const on = (channel, cb) => {
    let unlisten = null;
    let stopped = false;
    const attach = () =>
      T().webviewWindow.getCurrentWebviewWindow().listen(channel, (e) => cb(e.payload)).then((f) => {
        if (stopped) f();
        else unlisten = f;
      });
    if (T()) attach();
    else window.addEventListener("DOMContentLoaded", attach, { once: true });
    return () => {
      stopped = true;
      if (unlisten) unlisten();
    };
  };

  window.electronAPI = {
    getReceiveVolume: () =>
      T().core.invoke("ipc_invoke", { channel: "overlay:get-volume", payload: null }).catch(() => 1),
    onReceiveVolume: (cb) => on("overlay:volume", cb),
    getSavedLogin: () => invoke("auth:get-saved-login"),
    login: (username, password, remember = true) => invoke("auth:login", { username, password, remember }),
    browserLogin: (mode, remember = true) => invoke("auth:browser-login", { mode, remember }),
    cancelBrowserLogin: () => invoke("auth:cancel-browser-login"),
    dismissOverlay: (messageId) => send("overlay:dismiss", { messageId, status: "delivered" }),
    onShowOverlay: (cb) => on("overlay:show", cb),
    onHideOverlay: (cb) => on("overlay:hide", () => cb()),
    onStartOverlay: (cb) => on("overlay:start", cb),
    notifyOverlayReady: (messageId) => send("overlay:ready", { messageId }),
    notifyOverlayInitialized: () => send("overlay:initialized"),
    notifyOverlayFailed: (messageId) => send("overlay:failed", { messageId }),
    notifyOverlayCleared: () => send("overlay:cleared"),
    onDrawBegin: (cb) => on("draw:begin", cb),
    onDrawStroke: (cb) => on("draw:stroke", cb),
    onDrawClear: (cb) => on("draw:clear", cb),
    onDrawEnd: (cb) => on("draw:end", cb),
    notifyDrawIdle: () => send("draw:idle"),
  };

  window.desktopAPI = {
    getState: () => invoke("app:get-state"),
    onState: (cb) => on("app:state", cb),
    set: (key, value) => send("app:set", { key, value }),
    action: (name) => send("app:action", name),
    minimize: () => send("win:minimize"),
    close: () => send("win:close"),
    resizeToContent: (height) => send("win:resize-content", height),
    resizeMenu: (width, height) => send("menu:resize", { width, height }),
    hideMenu: () => send("menu:hide"),
    onOpenTab: (cb) => on("app:open-tab", cb),
    onPresence: (cb) => on("desktop:presence", cb),
    onFriendsUpdate: (cb) => on("desktop:friends", () => cb()),
    friends: {
      list: () => invoke("friends:list"),
      request: (username) => invoke("friends:request", username),
      accept: (id) => invoke("friends:accept", id),
      decline: (id) => invoke("friends:decline", id),
      remove: (id) => invoke("friends:remove", id),
      block: (id) => invoke("friends:block", id),
      unblock: (id) => invoke("friends:unblock", id),
    },
    uploadMedia: (payload) => invoke("media:upload", payload),
    sendMessage: (payload) => invoke("message:send", payload),
    pickMedia: () => invoke("dialog:pick-media"),
    pickAudio: () => invoke("dialog:pick-audio"),
  };

  // Window opacity (Electron's win.setOpacity) is done in CSS here.
  on("__sp:opacity", ({ from, to, ms }) => {
    const el = document.documentElement;
    el.style.transition = "none";
    el.style.opacity = String(from);
    if (ms > 0) {
      void el.offsetWidth;
      el.style.transition = `opacity ${ms}ms linear`;
    }
    el.style.opacity = String(to);
  });

  // macOS: the window has the native frame and traffic lights (app.rs
  // native_chrome), so the Windows-style minimize/close buttons go away, and
  // the tray popup becomes a rounded panel in a transparent window.
  if (/Mac/.test(navigator.platform || navigator.userAgent)) {
    const css = `
      html.sp-mac .titlebar .icon-btn[title="Minimize"],
      html.sp-mac .titlebar .icon-btn--close,
      html.sp-mac .updater__close { display: none !important; }
      html.sp-mac .updater__top { padding-left: 80px; }
      html.sp-mac.sp-menu, html.sp-mac body.menu-body { background: transparent; }
      html.sp-mac .menu {
        min-height: 100vh;
        border-radius: 12px;
        overflow: hidden;
        box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.1);
      }
    `;
    const addStyle = () => {
      document.documentElement.classList.add("sp-mac");
      if (location.pathname.endsWith("/menu.html")) document.documentElement.classList.add("sp-menu");
      const style = document.createElement("style");
      style.textContent = css;
      (document.head || document.documentElement).appendChild(style);
    };
    if (document.head) addStyle();
    else document.addEventListener("DOMContentLoaded", addStyle, { once: true });
  }

  // Electron honours `-webkit-app-region: drag`; Tauri needs startDragging().
  window.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || !T()) return;
    for (let el = e.target; el && el.nodeType === 1; el = el.parentElement) {
      const cs = getComputedStyle(el);
      const region = cs.getPropertyValue("-webkit-app-region") || cs.webkitAppRegion || cs.getPropertyValue("app-region");
      if (region === "no-drag") return;
      if (["BUTTON", "INPUT", "TEXTAREA", "SELECT", "A", "LABEL"].includes(el.tagName)) return;
      // Fallback if the engine hides the computed value: drag areas in theme.css.
      if (region === "drag" || (!region && el.matches(".titlebar__drag, .updater"))) {
        T().window.getCurrentWindow().startDragging().catch(() => {});
        return;
      }
    }
  }, true);
})();
