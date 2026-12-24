import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";
import { installAppearanceTheme } from "./lib/appearance";

// Set the theme attribute before React mounts every webview (main, tray, HUD, OSD).
// Storage and local events keep all same-origin windows on the committed theme.
const stopThemeSync = installAppearanceTheme();
if (import.meta.hot) import.meta.hot.dispose(stopThemeSync);

// The window is a WebView2 page: its Back / Reload / Save as / Print menu makes no sense in a desktop
// app. Browser shortcuts and autofill are off in tauri.conf.json; dev builds keep the menu for DevTools.
if (import.meta.env.PROD) {
  const isTextField = (el: EventTarget | null) =>
    el instanceof HTMLElement &&
    (el.isContentEditable ||
      el instanceof HTMLTextAreaElement ||
      (el instanceof HTMLInputElement && !["checkbox", "radio", "range", "button"].includes(el.type)));

  // Text fields keep the menu for copy and paste; FlowMix's own menus call preventDefault themselves.
  window.addEventListener("contextmenu", (e) => {
    if (!isTextField(e.target)) e.preventDefault();
  });
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
