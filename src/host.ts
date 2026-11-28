import { invoke as nativeInvoke } from "@tauri-apps/api/core";
import { isNative } from "./environment";
import { probeMediaCapabilities, type MediaCapabilities } from "./plugins/mediaCapabilities";

let browserMedia: MediaCapabilities | undefined;

/** 同一业务命令分别使用桌面 IPC 和服务器同源 HTTP，不伪造 Tauri 环境。 */
export async function invoke<T = unknown>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  if (isNative) return nativeInvoke<T>(command, args);
  if (command === "open_url" || command === "open_external_media") {
    const target = new URL(String(args.url));
    const allowed = command === "open_url" ? ["http:", "https:"] : ["http:", "https:", "magnet:", "ed2k:", "rtsp:", "rtmp:"];
    if (!allowed.includes(target.protocol) || target.username || target.password) throw new Error("不支持的外部地址");
    const opened = window.open(target.href, "_blank");
    if (opened) opened.opener = null;
    else throw new Error("浏览器阻止了打开，请允许此站点的弹出窗口");
    return undefined as T;
  }
  if (command === "debug_log") {
    // 浏览器错误只留在当前终端，不将可能包含凭据的运行期文本传到服务器。
    console.error(args.msg);
    return undefined as T;
  }
  const response = await fetch("/api/command", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", "X-HGhub-Client": "web" },
    // 每个调用都携带当前页面的快照，旧标签页不能误用另一台设备注册的能力。
    body: JSON.stringify({ command, args, ...(command === "hpp_manage" ? { media: browserMedia ??= probeMediaCapabilities() } : {}) }),
  });
  if (!response.ok && !response.headers.get("Content-Type")?.includes("application/json")) throw new Error(`服务器请求失败（HTTP ${response.status}）`);
  const result = await response.json() as { ok: true; value: T } | { ok: false; error: unknown };
  if (!result.ok) throw result.error;
  return result.value;
}
