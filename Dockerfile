# 前端与 Rust 均在目标架构构建，ARM64 服务器无需交叉编译工具链。
FROM node:22-bookworm-slim AS frontend
WORKDIR /app
RUN npm install --global pnpm@10
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml .npmrc ./
RUN pnpm install --frozen-lockfile
COPY index.html vite.config.ts tsconfig.json tsconfig.tests.json ./
COPY src ./src
COPY public ./public
COPY tests ./tests
COPY scripts/legacy-css.ts ./scripts/legacy-css.ts
RUN pnpm build

FROM rust:1.90-bookworm AS backend
WORKDIR /app
COPY src-tauri/crates/hpp ./src-tauri/crates/hpp
COPY src-tauri/vendor/rquickjs-sys ./src-tauri/vendor/rquickjs-sys
# 使用仓库的 QuickJS 补丁和锁文件，不安装 GTK、WebKit 或桌面运行时。
RUN cargo build --locked --manifest-path src-tauri/crates/hpp/Cargo.toml --features server --bin hghub-server --release -j 2

FROM debian:bookworm-slim
# Rust 构建镜像已携带系统 CA，运行层直接复制，无需额外安装桌面或网络工具。
COPY --from=backend /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN groupadd --gid 10001 hghub \
    && useradd --uid 10001 --gid hghub --no-create-home hghub \
    && mkdir /data && chown hghub:hghub /data
WORKDIR /app
COPY --from=frontend /app/dist ./dist
COPY --from=backend /app/src-tauri/crates/hpp/target/release/hghub-server /usr/local/bin/hghub-server
COPY LICENSE ./LICENSE
USER hghub
ENV HGHUB_BIND=0.0.0.0:8080 HGHUB_DATA_DIR=/data HGHUB_STATIC_DIR=/app/dist
EXPOSE 8080
ENTRYPOINT ["hghub-server"]
