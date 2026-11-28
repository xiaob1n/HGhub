import { isTauri } from "@tauri-apps/api/core";

export const APP_VERSION = __APP_VERSION__;
// 浏览器和原生端共用页面，但窗口操作只能出现在真实 Tauri 环境中。
export const isNative = isTauri();
const ua = navigator.userAgent;
export const platform = /Android/i.test(ua) ? "android" : /iPhone|iPad|iPod/i.test(ua) || /Macintosh/i.test(ua) && navigator.maxTouchPoints > 1 ? "ios" : /Macintosh|Mac OS X/i.test(ua) ? "macos" : /Linux/i.test(ua) ? "linux" : "windows";
export const isMobile = platform === "android" || platform === "ios";
