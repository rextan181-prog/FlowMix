import React from "react";
import ReactDOM from "react-dom/client";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { afterPaintOpportunity } from "./lib/webviewStartup";
import App from "./App";
import "./index.css";
import "./fusion.css";
import "./components/fusionPanels.css";
import { installAppearanceTheme } from "./lib/appearance";

// Set the theme attribute before React mounts every webview (main, tray, HUD, OSD).
// Storage and local events keep all same-origin windows on the committed theme.
const stopThemeSync = installAppearanceTheme();
const reflectVisibility = () => document.documentElement.toggleAttribute("data-flowmix-hidden", document.hidden);
reflectVisibility();
document.addEventListener("visibilitychange", reflectVisibility);
if (import.meta.hot) import.meta.hot.dispose(() => document.removeEventListener("visibilitychange", reflectVisibility));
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

function AppWithStartupSignal() {
  React.useEffect(() => {
    if (!isTauri() || getCurrentWindow().label !== "main") return;
    return afterPaintOpportunity(() => {
      void invoke("report_main_frontend_ready").catch(() => undefined);
    }, window);
  }, []);
  return <App />;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AppWithStartupSignal />
  </React.StrictMode>
);
