// 使用真实服务器、QuickJS 和浏览器，合成来源只监听本机，不读取正式数据。
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { chromium } from "playwright-core";
import { importTab } from "./frontend-navigation.mjs";

const root = resolve("."), data = await mkdtemp(join(tmpdir(), "hghub-server-"));
const executable = process.env.HGHUB_TEST_SERVER_EXECUTABLE || join(process.env.CARGO_TARGET_DIR || join(root, "src-tauri/crates/hpp/target"), "debug", process.platform === "win32" ? "hghub-server.exe" : "hghub-server");
const dockerImage = process.env.HGHUB_TEST_IMAGE;
const dockerPlatform = process.env.HGHUB_TEST_PLATFORM;
const containerName = `hghub-test-${process.pid}`;
const credentials = { username: "fixture", password: "server-fixture-secret-2026" };
const authorization = `Basic ${Buffer.from(`${credentials.username}:${credentials.password}`).toString("base64")}`;
const media = { codecs: ["h264"], formats: ["hls", "progressive"] };
const hlsKey = Buffer.from("0123456789abcdef");
let child, browser, clip, initialization, fragment, origin, sourceBase, serverError = "";
const seen = [];
const remoteRequests = [];
const mediaScript = '<script>fetch("/api/command",{method:"POST",headers:{"Content-Type":"application/json","X-HGhub-Client":"web"},body:JSON.stringify({command:"security_set",args:{strict:false}})});window.__HPP_MEDIA_SCRIPT_RAN__=true;</script>';

function listen(server, host = "127.0.0.1") {
  return new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, host, () => resolve(server.address().port)); });
}
async function freePort() {
  const server = createServer(); const port = await listen(server);
  await new Promise(resolve => server.close(resolve)); return port;
}
async function start() {
  const port = await freePort(); origin = `http://127.0.0.1:${port}`;
  const config = { HGHUB_USERNAME: credentials.username, HGHUB_PASSWORD: credentials.password, HGHUB_BIND: `127.0.0.1:${port}`, HGHUB_PUBLIC_ORIGIN: origin, HGHUB_DATA_DIR: data, HGHUB_STATIC_DIR: join(root, "dist"), HGHUB_STRICT: "false" };
  // 容器模式复用相同验收链路；媒体夹具仍由本机浏览器合成，不下载真实内容。
  const dockerArgs = ["run", "--rm", ...(dockerPlatform ? ["--platform", dockerPlatform] : []), "--name", containerName, "--security-opt", "no-new-privileges:true", "--cap-drop", "ALL", "--publish", `127.0.0.1:${port}:8080`, "--mount", `type=bind,source=${data},target=/data`, ...Object.entries({ ...config, HGHUB_BIND: "0.0.0.0:8080", HGHUB_DATA_DIR: "/data", HGHUB_STATIC_DIR: "/app/dist" }).flatMap(([key, value]) => ["--env", `${key}=${value}`]), dockerImage];
  child = spawn(dockerImage ? "docker" : executable, dockerImage ? dockerArgs : [], { cwd: root, windowsHide: true, env: { ...process.env, ...config }, stdio: ["ignore", "pipe", "pipe"] });
  let stderr = ""; child.stderr.on("data", chunk => { stderr += chunk; });
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`服务器启动超时：${stderr}`)), 30000);
    child.once("error", error => { clearTimeout(timer); reject(error); });
    child.once("exit", code => { serverError = stderr; clearTimeout(timer); reject(new Error(`服务器提前退出 ${code}：${stderr}`)); });
    createInterface({ input: child.stdout }).on("line", line => {
      if (line.trim().startsWith("{") && JSON.parse(line).ready) { clearTimeout(timer); resolve(); }
    });
  });
}
async function stop() {
  if (!child || child.exitCode !== null) return;
  const exited = new Promise(resolve => child.once("exit", resolve));
  if (dockerImage) {
    await new Promise((resolve, reject) => { const stop = spawn("docker", ["stop", "--timeout", "2", containerName], { stdio: "ignore", windowsHide: true }); stop.once("error", reject); stop.once("exit", code => code === 0 ? resolve() : reject(new Error(`停止测试容器失败：${code}`))); });
  } else child.kill();
  await exited; child = undefined;
}
async function command(command, args, options = {}) {
  const { capabilities = media, headers = {}, ...requestOptions } = options;
  return fetch(`${origin}/api/command`, { method: "POST", headers: { Authorization: authorization, Origin: origin, "Content-Type": "application/json", "X-HGhub-Client": "web", ...headers }, body: JSON.stringify({ command, args, media: capabilities }), ...requestOptions });
}
async function dispatch(action, params = {}, capabilities = media) {
  const response = await command("hpp_manage", { action, params }, { capabilities });
  const result = await response.json();
  assert.equal(response.status, 200, JSON.stringify(result));
  if (!result.ok) throw new Error(JSON.stringify(result.error)); return result.value;
}
function plugin() {
  return `export const meta={id:"fixture.server",name:"服务器合成影院",version:"1.0.0",protocol:1,allowInsecureHttp:true,defaultHeaders:{"X-Fixture-Token":"server-test"}};
export default hg=>({media:{getDetail({id}){return {id,title:"服务器合成影像",playlists:[{id:"main",episodes:[{id:"mp4",index:1,label:"普通视频"},{id:"hls",index:2,label:"HLS 视频"}]}]};},resolvePlayback({episodeId}){return {streams:[{url:"${sourceBase}/"+(episodeId==="hls"?"master.m3u8":"clip.mp4"),format:episodeId==="hls"?"hls":"progressive"}],subtitles:[{url:"${sourceBase}/subtitle.srt",format:"srt",label:"合成字幕",default:true}]};}},search:{async search({query},ctx){const response=await hg.http.fetch({url:"${sourceBase}/search",signal:ctx.signal});await hg.storage.set("lastQuery",query);return {items:[{id:"movie",title:response.data}]};}}});`;
}

const upstream = createServer((request, response) => {
  seen.push({ path: request.url, authorization: request.headers.authorization, cookie: request.headers.cookie, range: request.headers.range });
  let bytes, type;
  if (request.url === "/distribution/plugin.js") { remoteRequests.push(request.url); bytes = Buffer.from(plugin().replaceAll("fixture.server", "fixture.remote").replaceAll("服务器合成影院", "远程合成影院")); type = "text/javascript"; }
  else if (request.url === "/distribution/list.json") { remoteRequests.push(request.url); bytes = Buffer.from(JSON.stringify({ name: "远程合成列表", plugins: [{ id: "fixture.remote", name: "远程合成影院", version: "1.0.0", url: "plugin.js" }] })); type = "application/json"; }
  else if (request.url === "/search") { bytes = Buffer.from("服务器合成影像"); type = "text/plain; charset=utf-8"; response.setHeader("Set-Cookie", "fixture-session=persisted; Path=/; HttpOnly"); }
  else if (request.url === "/clip.mp4") { bytes = clip; type = "video/mp4"; }
  else if (request.url === "/init.mp4") { bytes = initialization; type = "video/mp4"; }
  else if (request.url === "/segment.m4s") { bytes = fragment; type = "video/mp4"; }
  else if (request.url === "/key.bin") { bytes = hlsKey; type = "application/octet-stream"; }
  else if (request.url === "/master.m3u8") { bytes = Buffer.from('#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=300000\nlist.m3u8\n'); type = "application/vnd.apple.mpegurl"; }
  else if (request.url === "/list.m3u8") { bytes = Buffer.from('#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:7\n#EXT-X-KEY:METHOD=AES-128,URI="key.bin",IV=0x00000000000000000000000000000000\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:6.1,\nsegment.m4s\n#EXT-X-ENDLIST\n'); type = "application/vnd.apple.mpegurl"; }
  else if (request.url === "/subtitle.srt") { bytes = Buffer.from("1\n00:00:00,000 --> 00:00:04,000\n服务器合成字幕\n"); type = "text/plain; charset=utf-8"; }
  else if (request.url === "/hostile.html") { bytes = Buffer.from(mediaScript); type = "text/html"; }
  else if (request.url === "/hostile.svg") { bytes = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg">${mediaScript}</svg>`); type = "image/svg+xml"; }
  else { response.writeHead(404); return response.end(); }
  if (request.headers["x-fixture-token"] !== "server-test" && request.url !== "/search" && !request.url.startsWith("/distribution/")) { response.writeHead(403); return response.end(); }
  let status = 200, start = 0, end = bytes.length - 1;
  const headers = { "Content-Type": type, "Accept-Ranges": "bytes" };
  if (request.headers.range) {
    const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range);
    if (!range || Number(range[1]) >= bytes.length) { response.writeHead(416, { "Content-Range": `bytes */${bytes.length}` }); return response.end(); }
    start = Number(range[1]); end = range[2] ? Math.min(Number(range[2]), end) : end;
    status = 206; headers["Content-Range"] = `bytes ${start}-${end}/${bytes.length}`;
  }
  headers["Content-Length"] = end - start + 1; response.writeHead(status, headers);
  response.end(request.method === "HEAD" ? undefined : bytes.subarray(start, end + 1));
});

try {
  sourceBase = `http://${dockerImage ? "host.docker.internal" : "127.0.0.1"}:${await listen(upstream, dockerImage ? "0.0.0.0" : "127.0.0.1")}`;
  browser = await chromium.launch({ headless: true, executablePath: process.env.BROWSER_EXECUTABLE || (process.platform === "win32" ? "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe" : undefined), args: ["--autoplay-policy=no-user-gesture-required"] });
  const recorder = await browser.newPage(); await recorder.goto("about:blank");
  clip = Buffer.from(await recorder.evaluate(async () => {
    const type = ["video/mp4;codecs=avc1.42001E", "video/mp4;codecs=avc1.42E01E", "video/mp4"].find(type => MediaRecorder.isTypeSupported(type));
    if (!type) throw new Error("浏览器不支持合成 MP4 录制");
    const canvas = document.createElement("canvas"); canvas.width = 320; canvas.height = 180;
    const stream = canvas.captureStream(20), recorder = new MediaRecorder(stream, { mimeType: type }), chunks = [];
    const finished = new Promise(resolve => { recorder.onstop = resolve; }); recorder.ondataavailable = event => chunks.push(event.data); recorder.start();
    const context = canvas.getContext("2d"), began = performance.now();
    await new Promise(resolve => { const draw = () => { context.fillStyle = "#19334a"; context.fillRect(0, 0, 320, 180); context.fillStyle = "#60cdff"; context.fillRect(((performance.now() - began) / 20) % 280, 80, 40, 40); if (performance.now() - began < 6000) requestAnimationFrame(draw); else resolve(); }; draw(); });
    recorder.stop(); await finished; stream.getTracks().forEach(track => track.stop());
    return Array.from(new Uint8Array(await new Blob(chunks).arrayBuffer()));
  })); await recorder.close();
  let firstFragment;
  for (let offset = 0; offset < clip.length;) { const size = clip.readUInt32BE(offset); assert(size >= 8); if (clip.toString("ascii", offset + 4, offset + 8) === "moof") { firstFragment = offset; break; } offset += size; }
  assert(firstFragment);
  const { createCipheriv } = await import("node:crypto");
  const encrypt = bytes => { const cipher = createCipheriv("aes-128-cbc", hlsKey, Buffer.alloc(16)); return Buffer.concat([cipher.update(bytes), cipher.final()]); };
  initialization = encrypt(clip.subarray(0, firstFragment)); fragment = encrypt(clip.subarray(firstFragment));
  await start();
  for (const path of ["/", "/api/command", "/hpp/not-a-session/0", "/missing"]) {
    const response = await fetch(origin + path); assert.equal(response.status, 401); assert.match(response.headers.get("www-authenticate"), /Basic/);
  }
  for (const badOrigin of ["https://foreign.example", "null", ""]) {
    assert.equal((await command("app_boot", {}, { headers: { Origin: badOrigin } })).status, 403);
  }
  assert.equal((await command("app_boot", {}, { headers: { "Sec-Fetch-Site": "same-site" } })).status, 403);
  assert.equal((await command("app_boot", {}, { headers: { "X-HGhub-Client": "" } })).status, 403);
  const noOrigin = await fetch(`${origin}/api/command`, { method: "POST", headers: { Authorization: authorization, "Content-Type": "application/json", "X-HGhub-Client": "web" }, body: JSON.stringify({ command: "app_boot", args: {} }) });
  assert.equal(noOrigin.status, 403);
  for (const location of ["/etc/passwd", "file:///etc/passwd", "content://fixture/file"]) {
    const response = await command("hpp_manage", { action: "distribution.preview", params: { locations: [location], requestId: crypto.randomUUID() } });
    assert.equal((await response.json()).ok, false);
  }
  console.log("通过：静态/API/媒体认证、同源写入和服务器文件边界");
  // 合成来源直接连接本机，不让开发机的出站代理改变验证链路。
  await dispatch("proxy.set", { mode: "off", url: "" });
  await dispatch("import", { code: plugin() });
  const preview = await dispatch("distribution.preview", { locations: [`${sourceBase}/distribution/list.json`], requestId: crypto.randomUUID() });
  assert(!remoteRequests.includes("/distribution/plugin.js"), "列表预览不能提前下载未选插件");
  const installed = await dispatch("distribution.apply", { token: preview.token, selected: preview.items.map(item => item.key), requestId: crypto.randomUUID() });
  assert.equal(installed.items[0].plugin.meta.id, "fixture.remote");
  await dispatch("remove", { id: "fixture.remote" });
  assert.equal((await dispatch("call", { id: "fixture.server", method: "search.search", args: { query: "服务器" }, requestId: crypto.randomUUID() })).items[0].title, "服务器合成影像");
  const prepared = await dispatch("media.prepare", { id: "fixture.server", args: { mediaId: "movie", episodeId: "mp4", playlistId: "main", reason: "play" }, requestId: crypto.randomUUID() });
  assert.match(prepared.url, /^\/hpp\//);
  const noAuthMedia = await fetch(origin + prepared.url); assert.equal(noAuthMedia.status, 401);
  assert.equal(noAuthMedia.headers.get("x-content-type-options"), "nosniff");
  for (const [method, range, status] of [["HEAD", undefined, 200], ["GET", "bytes=2-5", 206], ["GET", `bytes=${clip.length + 1}-`, 416]]) {
    const response = await fetch(origin + prepared.url, { method, headers: { Authorization: authorization, ...(range ? { Range: range } : {}) } });
    assert.equal(response.status, status); assert.equal(response.headers.get("access-control-allow-origin"), null);
    assert.match(response.headers.get("content-security-policy"), /sandbox/);
    if (status === 206) assert.deepEqual(Buffer.from(await response.arrayBuffer()), clip.subarray(2, 6));
    else await response.arrayBuffer();
  }
  const different = { codecs: [], formats: [] };
  assert.equal((await (await command("hpp_manage", { action: "host.media.configure", params: different }, { capabilities: different })).json()).ok, false);
  const unchanged = await fetch(origin + prepared.url, { headers: { Authorization: authorization } });
  assert.equal(unchanged.status, 200); await unchanged.arrayBuffer();
  await dispatch("media.release", { sessionId: prepared.sessionId }, different);
  const hlsMedia = await dispatch("media.prepare", { id: "fixture.server", args: { mediaId: "movie", episodeId: "hls", reason: "play" }, requestId: crypto.randomUUID() });
  const master = await (await fetch(origin + hlsMedia.url, { headers: { Authorization: authorization } })).text();
  assert.match(master, /\/hpp\//); assert(!master.includes(sourceBase));
  const variantUrl = master.split("\n").find(line => line.startsWith("/hpp/"));
  const variant = await (await fetch(origin + variantUrl, { headers: { Authorization: authorization } })).text();
  assert.match(variant, /#EXT-X-MAP:URI="\/hpp\//);
  const keyUrl = /#EXT-X-KEY:[^\n]*URI="([^"]+)"/.exec(variant)[1];
  assert.match(keyUrl, /^\/hpp\//);
  assert.deepEqual(Buffer.from(await (await fetch(origin + keyUrl, { headers: { Authorization: authorization } })).arrayBuffer()), hlsKey);
  assert(!variant.includes(sourceBase));
  const subtitle = hlsMedia.playback.subtitles[0]; assert.match(subtitle.url, /^\/hpp\//);
  assert.match(await (await fetch(origin + subtitle.url, { headers: { Authorization: authorization } })).text(), /^WEBVTT/);
  await dispatch("media.release", { sessionId: hlsMedia.sessionId });
  assert.equal((await fetch(origin + hlsMedia.url, { headers: { Authorization: authorization } })).status, 404);
  console.log("通过：真实 QuickJS、同源 Range/HEAD/416、能力冲突保留会话和无条件清理");
  const asset = await dispatch("assets.prepare", { id: "fixture.server", assets: [`${sourceBase}/hostile.html`, `${sourceBase}/hostile.svg`] });
  const isolated = await browser.newContext({ httpCredentials: credentials }); const hostile = await isolated.newPage();
  const escapedRequests = []; hostile.on("request", request => { if (request.url().endsWith("/api/command")) escapedRequests.push(request.url()); });
  for (const url of asset.urls) {
    await hostile.goto(origin + url);
    assert.equal(await hostile.evaluate(() => window.__HPP_MEDIA_SCRIPT_RAN__), undefined);
  }
  assert.deepEqual(escapedRequests, [], "媒体中的脚本不能对同源 API 发起命令"); await isolated.close();
  await dispatch("media.release", { sessionId: asset.sessionId });
  await dispatch("host.media.configure", different, different);
  // 旧页面回到自己的快照时必须重新注册，不能静默沿用另一终端的空能力。
  await dispatch("list", {}, media);
  assert(seen.every(request => request.authorization === undefined), "浏览器 Basic 凭据不得流向上游");
  await dispatch("library.put", { pluginId: "fixture.server", item: { id: "movie", title: "服务器合成影像" }, favorite: true });
  await dispatch("library.progress.set", { pluginId: "fixture.server", mediaId: "movie", playlistId: "main", episodeId: "mp4", positionSec: 2, durationSec: 6 });
  await stop(); await start();
  assert.equal((await dispatch("list"))[0].meta.id, "fixture.server");
  assert.equal((await dispatch("library.list"))[0].favorite, true);
  assert.equal((await dispatch("library.progress.get", { pluginId: "fixture.server", mediaId: "movie", playlistId: "main", episodeId: "mp4" })).positionSec, 2);
  const boot = await (await command("app_boot", {})).json(); assert.equal(boot.value.strict_security, false);
  const strict = await (await command("security_set", { strict: true })).json(); assert.equal(strict.value, true);
  await command("security_set", { strict: false });
  assert.match(await readFile(join(data, "hpp/fixture.server/storage.json"), "utf8"), /服务器/);
  assert.match(await readFile(join(data, "hpp/fixture.server/cookies.json"), "utf8"), /fixture-session/);
  await dispatch("call", { id: "fixture.server", method: "search.search", args: { query: "重启后的Cookie" }, requestId: crypto.randomUUID() });
  assert.match(seen.filter(request => request.path === "/search").at(-1).cookie, /fixture-session=persisted/);
  console.log("通过：恶意媒体脚本隔离、上游无宿主凭据、重启保留插件/存储/收藏/进度");
  const context = await browser.newContext({ httpCredentials: credentials });
  await context.addInitScript(() => { localStorage.setItem("hpp.startPage", JSON.stringify("search")); localStorage.setItem("hpp.preferences", JSON.stringify({ homeAutoPlay: false, autoNext: false })); });
  const page = await context.newPage(), errors = [], apiErrors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("response", response => { if (response.url().endsWith("/api/command") && !response.ok()) apiErrors.push(response.status()); });
  await page.goto(origin); await page.getByRole("textbox", { name: "搜索所有插件" }).waitFor();
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "插件中心", exact: true }).click();
  await page.getByText("已就绪", { exact: true }).waitFor({ state: "attached" });
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "搜索", exact: true }).click();
  assert.equal(await page.getByRole("button", { name: "关闭窗口", exact: true }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "最小化", exact: true }).count(), 0);
  await page.getByRole("textbox", { name: "搜索所有插件" }).fill("服务器");
  await page.locator(".hpp-search").getByRole("button", { name: "搜索", exact: true }).click();
  await page.getByRole("button", { name: /服务器合成影像/ }).first().click();
  await page.getByRole("button", { name: "普通视频", exact: true }).click();
  await page.waitForFunction(() => document.querySelector("video")?.currentTime > 0.3);
  await page.evaluate(() => { document.querySelector("video").currentTime = 2; });
  await page.waitForFunction(() => document.querySelector("video")?.currentTime > 2.2);
  await page.getByRole("button", { name: "选集", exact: true }).click();
  await page.getByRole("button", { name: "HLS 视频", exact: true }).click();
  await page.getByRole("button", { name: "关闭面板", exact: true }).click();
  await page.waitForFunction(() => document.querySelector("video")?.currentTime > 0.5);
  assert(seen.some(request => request.path === "/segment.m4s"), "HLS 必须实际请求合成分片");
  await page.getByRole("button", { name: "更多", exact: true }).click();
  await page.getByRole("button", { name: "画质与线路", exact: true }).click();
  await page.getByRole("button", { name: "刷新播放", exact: true }).click();
  await page.waitForFunction(() => document.querySelector("video")?.currentTime > 0.5);
  await page.getByRole("button", { name: "关闭面板", exact: true }).click();
  await page.getByRole("button", { name: "返回", exact: true }).click();
  await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "插件中心", exact: true }).click();
  await importTab(page);
  const uploaded = plugin().replaceAll("fixture.server", "fixture.upload").replaceAll("服务器合成影院", "上传合成影院");
  await page.locator('input[type="file"]').setInputFiles([
    { name: "invalid.js", mimeType: "text/javascript", buffer: Buffer.from([255]) },
    { name: "fixture.js", mimeType: "text/javascript", buffer: Buffer.from(uploaded) },
  ]);
  await page.locator(".hpp-distribution-results").getByText(/invalid.js.*UTF-8/).waitFor();
  await page.locator(".hpp-distribution-results").getByText(/上传合成影院.*已安装/).waitFor();
  assert.deepEqual(errors, []);
  assert.deepEqual(apiErrors, [], "正常单页流程不应发生能力竞争或接口失败");
  await context.close(); console.log("通过：生产浏览器页面、真实 MP4/HLS 解码与拖动、用户本地 JS 上传");
  console.log("服务器专项验证完成");
} catch (error) {
  if (serverError) console.error(serverError);
  throw error;
} finally {
  await browser?.close(); await stop(); upstream.closeAllConnections(); await new Promise(resolve => upstream.close(resolve)); await rm(data, { recursive: true, force: true });
}
