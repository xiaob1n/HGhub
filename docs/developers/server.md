# 单人服务器部署

服务器入口复用 HGhub 的 Rust/QuickJS 插件宿主，通过浏览器访问原有播放器。Dockerfile 按目标架构原生构建，可用于 Linux ARM64 与 x86_64；不需要图形界面、Tauri、GTK 或 WebKit。实际编译、容器与设备验证结果以[支持状态](status.md)为准。

## 范围

- 单人私用、一个服务进程、一个专用数据卷。插件、登录 Cookie、插件存储、收藏、观看进度与解析器偏好保存在服务器；主题、音量、搜索历史和来源显隐等界面偏好仍保存在各浏览器。
- 支持上传用户设备上的 `.js` 文件、粘贴代码、HTTP(S) 插件/列表地址与订阅；不允许通过网页读取服务器本地路径，也不支持上传带相对文件引用的本地列表。请将列表与 JS 托管为 HTTPS 地址。
- 视频在访问端浏览器解码，服务器不转码。MP4/HLS 的可播放编码取决于该浏览器；上游接口、图片与视频经过服务器网络层，会消耗服务器流量。
- 无图形宿主不声明 `webview`：依赖原生网页登录窗口的插件不兼容。账号密码、验证码等插件表单仍按插件能力提供。
- 使用同一套全局解码能力快照，不支持同时使用能力不同的浏览器播放。有未释放的图片、暂停或预备会话时，另一套能力注册会明确失败，而不是中断旧播放。切换设备前关闭旧页面；异常关闭留下会话时可重启服务释放，持久数据不受影响。
- 保留桌面客户端，不读取、不迁移桌面数据目录，不引入多账号或跨用户隔离。不要启动多个容器同时写同一个数据卷。

## 1. 服务器要求

在 Linux ARM64 服务器上安装 Docker Engine 和 Docker Compose 插件，确认：

```bash
uname -m
docker version
docker compose version
```

ARM64 通常显示 `aarch64`。构建时需要访问 Docker Hub、npm 与 crates.io；首次编译会下载依赖，低内存机器可先配置交换空间。项目 Dockerfile 将 Rust 编译并发限制为 2。

## 2. 配置访问入口

将包含本次改动的项目文件上传到服务器，在项目根目录创建 `.env`。该文件已被 Git 忽略，不放到公开目录。

```dotenv
HGHUB_USERNAME=owner
HGHUB_PASSWORD=请替换为至少16字符的随机密码
HGHUB_PUBLIC_ORIGIN=http://localhost:8080
```

`HGHUB_PUBLIC_ORIGIN` 是**浏览器地址的协议、主机和端口**，不能包含路径、查询或片段。例如 `https://video.example.com` 或 `http://localhost:8080`。服务以该值检查 Host 与 API Origin；反向代理必须保留原始 Host。

所有页面、API、媒体和错误响应都需要 HTTP Basic 认证，浏览器首次访问时弹出用户名/密码输入框。没有默认账号或免认证模式。不要把账号密码写进网址。

默认端口只绑定服务器的 `127.0.0.1:8080`。推荐先使用 SSH 隧道，无需准备域名：

```bash
# 在自己的电脑上运行，your-server 替换为 SSH 地址。
ssh -N -L 8080:127.0.0.1:8080 user@your-server
```

随后本机浏览器打开 `http://localhost:8080`，此时 `.env` 中的公开 origin 保持上面的值。若本机使用其他端口，隧道左侧端口和公开 origin 一起更改。

## 3. 构建并启动

在服务器的项目根目录执行：

```bash
docker compose up -d --build
docker compose logs -f hghub
```

ARM64 服务器会选用 ARM64 的 Node/Rust/Debian 基础镜像，并在 ARM64 中编译 QuickJS；不强制 `linux/amd64`。

打开浏览器、完成认证后，到“插件中心 → 导入与订阅”导入自己的插件。应用不内置内容源，也不提供第三方插件列表。

## 4. 使用 HTTPS 域名

已有 Nginx、Caddy 或 NAS 反向代理时，将 `.env` 的 origin 改为域名，例如：

```dotenv
HGHUB_PUBLIC_ORIGIN=https://video.example.com
```

代理从宿主机访问 `127.0.0.1:8080`，保留 Host、Authorization、Origin、Range 和 If-Range；不要移除媒体的认证头，也不要将浏览器认证信息附加到上游内容站点。

服务器界面的“代理访问”配置的是服务器出站代理，Docker 中的 `127.0.0.1` 指容器自身。若使用宿主机上的代理，应提供容器可达的地址，不能填写访问端电脑的 loopback 地址。

Nginx 的 location 配置示例（放在已配置证书的 HTTPS server 中）：

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_cache off;
    proxy_buffering off;
    proxy_read_timeout 300s;
    client_max_body_size 16m;
}
```

应用应独占域名根路径，不支持挂载到 `/hghub/` 等子路径。公网访问使用 HTTPS；不要直接把携带 Basic 密码的 HTTP 端口暴露到公网。如果反向代理也在 Docker 中，使用专用 Docker 网络访问服务端口，不要把无 TLS 端口发布到公网。

修改 `.env` 后执行：

```bash
docker compose up -d
```

## 5. 数据、更新和备份

命名卷 `hghub-data` 挂载到容器 `/data`，保存安全模式、代理配置，以及 `hpp/` 内的插件、Cookie、存储、片库和更新状态。重启或重建容器不删除该卷；临时媒体会话与解码能力不跨重启保留。

```bash
# 重启：释放临时媒体会话，不清除持久数据。
docker compose restart hghub

# 更新：先上传新的项目源码，再重新构建。
docker compose up -d --build

# 停止：保留命名卷。
docker compose down
```

不要为普通更新运行 `docker compose down -v`，该选项会删除数据卷。备份时先停止服务，通过 Docker 或 NAS 的卷备份功能保存整个 `/data`，然后再启动；恢复也在服务停止时进行，不只复制索引文件。

## 6. 不用 Docker 的本地验证

Node.js 22、pnpm 10、Rust 1.90 及 C 编译器准备完成后：

```bash
pnpm install --frozen-lockfile
pnpm build
cargo build --locked --manifest-path src-tauri/crates/hpp/Cargo.toml --features server --bin hghub-server

export HGHUB_USERNAME=owner
export HGHUB_PASSWORD='替换为至少16字符的随机密码'
export HGHUB_PUBLIC_ORIGIN=http://127.0.0.1:8080
src-tauri/crates/hpp/target/debug/hghub-server
```

默认监听 `127.0.0.1:8080`，从 `dist/` 提供前端，数据保存在 `data/`。可用 `HGHUB_BIND`、`HGHUB_STATIC_DIR`、`HGHUB_DATA_DIR` 改变地址和目录。生产使用专用数据目录，不能把静态目录指向仓库根或数据卷。

构建或下载失败时，先按日志区分镜像拉取、npm 依赖与 Rust 依赖下载；这些阶段都发生在应用启动之前。不要为绕过下载问题删除锁文件或 `--locked`。可在部署机器配置自己的网络代理或包镜像，源码默认保留官方依赖来源。

服务器专项验证入口为 `pnpm test:server`：使用临时数据目录和合成本机来源，验证 HTTP 保护、真实插件调用、同源媒体和重启持久化，不读取正式插件或凭据。

已构建镜像后，也可在安装了 Node.js、项目依赖和可用 Chromium/Edge 的 Docker Desktop 开发机上执行 `HGHUB_TEST_IMAGE=hghub-server:local node scripts/test-server.mjs`，使用临时容器运行同一组验收；模拟 ARM64 时另设 `HGHUB_TEST_PLATFORM=linux/arm64`。该模式只使用脚本创建的临时数据目录和测试凭据，通过 `host.docker.internal` 访问本机合成来源，不连接正式实例。普通 Linux 服务器优先使用前述构建与实际浏览器验收。
