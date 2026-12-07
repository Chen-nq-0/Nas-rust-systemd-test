# Rust NAS

Rust NAS 是面向 Arch Linux 的单机 NAS 管理服务。`nasd` 提供 Axum API 和同源静态资源，`nas-privd` 是独立的 root 特权助手，`nas-web` 使用 GPUI Web 与单线程 WASM。阶段和验收记录见 [路线图](../docs/ROADMAP.md) 与 [技术栈](../docs/TECH_STACK.md)。

## 开发

在 NAS 的项目根目录用 mise 安装固定工具后，运行检查和同源开发预览。

```bash
mise trust
mise install rust github:trunk-rs/trunk
mise install cargo:wasm-bindgen-cli
mise run check
mise run dev
```

页面地址为 `http://127.0.0.1:8080/`；首次打开会引导创建管理员，之后使用 Cookie 会话登录。`GET /api/v1/health` 提供就绪状态，`GET /api/v1/openapi.json` 提供接口定义；管理员可用 `POST /api/v1/audit/prune` 手动清理审计记录。首次启动用 `POST /api/v1/auth/bootstrap` 创建管理员，之后通过 Cookie 会话访问 `/api/v1/auth/me`、`/users`、`/audit`、`/jobs` 和 `/system/services/{unit}`。开发数据库默认为 `.nasd/nasd.sqlite3`。可用环境变量 `NASD_LISTEN`、`NASD_DB_PATH`、`NASD_WEB_DIST`、`NASD_PRIVD_SOCKET`、`NASD_AUDIT_RETENTION_DAYS`（审计保留天数，默认 90，最小 1）、`NASD_TRUSTED_PROXIES`（逗号分隔的可信反向代理 IP 或 CIDR 网段，如 `127.0.0.1,10.0.0.0/24`，仅这些对端的 `X-Forwarded-For` 会被采信）和 `RUST_LOG` 调整监听、数据库路径、静态目录、特权 Socket、审计保留、可信代理和日志等级；未设置 `NASD_PRIVD_SOCKET` 时系统服务查询返回 503。

## 构建

```bash
mise run release
```

构建产物位于 `target/release/nasd`、`target/release/nas-privd` 和 `crates/nas-web/dist/`。特权助手需要设置 `NAS_PRIVD_ALLOWED_UID` 与 `NAS_PRIVD_SOCKET`，部署示例见 `deploy/`。首次构建需要预取锁定的 Cargo 依赖。依赖预取完成后，可用 `CARGO_NET_OFFLINE=true mise run release` 离线重建。`acceptance/m0-transfer-fixture` 为独立的同源原型验收服务，复现方法见技术栈文档。
