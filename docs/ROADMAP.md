# ROADMAP --- Rust NAS 开发路线图

## 开发原则

-   按阶段交付，不一次性生成整个 NAS。
-   每个阶段都必须能构建、运行和验证。
-   先验证 GPUI Web 的真实浏览器能力，再开发完整 UI。
-   先做只读功能，再做写操作和特权操作。
-   所有危险操作先完成安全设计和回滚设计。
-   完成一项功能后同步更新本文档。

## M0：GPUI Web 技术验证

目标：确认 GPUI Web 能满足浏览器 NAS 管理界面的基本需求。

### M0 任务

-   [x] 选定 Zed 官方仓库，固定 v1.31.0 对应的 Git revision `d62d34e7670e83f6972ce583a54530bab66e8d9e`，并记录 GPUI 核心、平台、Web 后端和渲染器的同源依赖。 [前端技术栈](TECH_STACK.md)
-   [x] 在 NAS 通过 mise 安装并验收 Rust、WASM 目标和标准库、Trunk 和 wasm-bindgen-cli。 [安装与复现](TECH_STACK.md#32-单线程原型构建)
-   [x] 创建最小单线程 GPUI Web 原型，在 NAS 完成 WASM 检查与离线 Trunk release 构建。 [构建与验收记录](TECH_STACK.md#32-单线程原型构建)
-   [x] 验证单 Canvas 首帧、WebGPU/WebGL2、Auto 回退、渲染错误提示与无跨源隔离头的单线程启动。2026-12-07 在 Chrome 158 实测通过；双后端失败原本停在启动提示，同项补齐了 8 秒启动检查。 [验收记录](../acceptance/2026-12-07-browser-startup.md)
-   [x] 验证中文字体和 IME。2026-12-07 在 Chrome 158 实测：随包 Noto Sans SC 与 IBM Plex Sans 回退链正常，CDP 模拟组合、候选更新与提交均正确，无重复提交或缺字。 [验收记录](../acceptance/2026-12-07-browser-font-ime.md)
-   [x] 验证键盘、鼠标、触控、窗口缩放和基本无障碍。Chrome 158 通过双向 Tab、文本编辑、鼠标与模拟触摸定位、200% 页面缩放和可访问性树检查。 [实测记录](TECH_STACK.md#35-输入与基础无障碍)
-   [x] 验证浏览器文件选择、拖放、上传和下载适配。Chrome 158 通过同源上传、下载和 1 MiB 上限检查。 [实测记录](TECH_STACK.md#36-浏览器文件传输)
-   [x] 验证 URL 路由、深链接、刷新、前进和后退。Chrome 158 验证地址、导航状态和页面标题同步。 [实测记录](TECH_STACK.md#37-url-路由)
-   [x] 记录浏览器兼容矩阵和已知限制。2026-12-07 已用最终 release 复验并归档原始日志、截图和脚本。 [兼容矩阵](TECH_STACK.md#38-m0-浏览器兼容矩阵)

Arch Linux x86_64 NAS 已使用项目配置验收 Rust 和 Cargo 1.100.0、rustfmt、Clippy、`wasm32-unknown-unknown` 标准库、Trunk 0.22.2 和 wasm-bindgen CLI 0.2.129。固定提交的上游 nightly `check_wasm` 已通过。项目 WASM 检查与离线 Trunk release 构建已通过。真实浏览器启动与中文字体/IME 验收已于 2026-12-07 完成，输入与基础无障碍已验收。文件传输已通过同源端到端测试。URL 路由与最终浏览器回归已验收。M0 于 2026-12-07 完成。 [项目 mise.toml](../rust-nas/mise.toml) [上游 CI](https://github.com/zed-industries/zed/actions/runs/46910643557/job/143565681528)

### M0 验收

-   至少在项目目标浏览器中稳定启动。
-   GPU 初始化失败时有明确错误界面。
-   中文输入和基本交互可用。
-   文件选择和小文件传输可用。
-   没有引入 Node.js 前端构建链。

## M1：工程骨架

任务：

-   [x] 建立 Cargo Workspace。2026-12-07 将 `nas-web` 纳入根工作区并通过构建及浏览器回归。 [验收记录](TECH_STACK.md#71-m1-cargo-workspace)
-   [x] 建立 `mise.toml` 并固定所有工具版本。已在隔离目录重新安装并验收。 [复现记录](TECH_STACK.md#72-固定工具链的干净环境复现)
-   [x] 建立 `nas-core`、`nas-protocol`、`nas-api`、`nasd`、`nas-web`。 五个 crate 已纳入工作区，共享协议通过原生和 WASM 编译。 [验收记录](TECH_STACK.md#73-m1-crate-边界)
-   [x] 建立 Axum 健康检查 API。 在 NAS 实测启动、健康响应、OpenAPI 与停止。 [验收记录](TECH_STACK.md#74-m1-健康检查与-openapi)
-   [x] 建立 GPUI Web 应用壳和基础导航。 同源健康状态及桌面、窄屏导航已通过真实浏览器验收。 [验收记录](TECH_STACK.md#75-m1-应用壳与同源服务)
-   [x] 建立 SQLite 连接和 migration。 空库迁移、WAL、重启保留及健康检查 503 已验证。 [验收记录](TECH_STACK.md#76-m1-sqlite-连接与迁移)
-   [x] 建立 tracing 日志和统一错误格式。 结构化启动、失败与停止日志及 JSON 错误契约已验收。 [验收记录](TECH_STACK.md#77-m1-日志与-http-错误)
-   [x] 建立本地开发、测试和 release 构建流程。 已通过 mise 开发、检查与 release 入口验收，基础 CI 已落盘。 [验收记录](TECH_STACK.md#78-m1-开发与-release-流程)
-   [x] 编写 systemd unit 草案。 unit 检查和临时安装目录的普通用户启动停止已通过。 [验收记录](TECH_STACK.md#79-m1-systemd-unit-草案)

验收：

-   [x] 后端可启动并响应健康检查。
-   [x] WASM 前端可加载并访问后端。
-   [x] 前后端共享协议可同时编译 native 和 wasm32。
-   [x] mise 可在干净环境复现工具版本。

2026-12-07 在 NAS 用隔离的 mise、Cargo 和 Rustup 目录从空目标目录执行 `mise run check` 与 `mise run release`，生成 `nasd` 和同源 release，锁文件未变。同一 release 在 Windows Chrome 158 通过同源健康状态、桌面与窄屏导航，以及 M0 图形后端、中文输入、无障碍、文件传输和路由回归。 [M1 验收记录](TECH_STACK.md#710-m1-验收汇总)

## M2：安全与系统底座

任务：

-   [x] 首次管理员初始化。空库可创建唯一管理员并自动登录，重复初始化返回 409。 [验收记录](TECH_STACK.md#81-首次初始化与管理会话)
-   [x] 登录、会话、Argon2id 和 RBAC。会话中间件、管理员/普通/只读三角色与用户创建接口已验收。 [验收记录](TECH_STACK.md#82-角色与权限中间件)
-   [x] API 权限中间件。受保护路由统一校验 Cookie 会话，管理员操作返回 403。 [验收记录](TECH_STACK.md#82-角色与权限中间件)
-   [x] 审计事件模型。初始化、登录、登出、建用户和建任务均入审计，管理员可分页查询。 [验收记录](TECH_STACK.md#83-审计事件)
-   [x] 后台任务模型和 SSE 事件。`database.optimize` 真实执行并推送状态；SSE 使用 Cookie 会话。 [验收记录](TECH_STACK.md#84-后台任务与-sse)
-   [x] `nas-privd` Unix Socket 原型。独立进程、对端 UID 校验、长度前缀帧。 [验收记录](TECH_STACK.md#85-特权助手与只读系统查询)
-   [x] 特权助手身份验证和强类型 RPC。只有 `ping` 与 `service_status`，任意命令 JSON 被拒绝。 [验收记录](TECH_STACK.md#85-特权助手与只读系统查询)
-   [x] systemd 服务只读状态查询。固定 `systemctl show` 参数、unit 名校验、超时与输出限制。 [验收记录](TECH_STACK.md#85-特权助手与只读系统查询)
-   [x] 行内操作的原生无障碍按钮。任务取消、会话撤销、用户禁用/角色/删除、审计清理均为独立 `<button>`，可 Tab 聚焦并用 Enter 激活。 [验收记录](TECH_STACK.md#810-行内无障碍按钮与无头验收2026-12-07)
-   [x] 用户创建表单。管理员页可直接填写用户名与密码并选择角色创建用户，不再只能走 API。 [验收记录](TECH_STACK.md#810-行内无障碍按钮与无头验收2026-12-07)
-   [x] Web 中文用户名。2026-12-08，API 验收通过，旧版 ASCII 账号可继续登录；Chrome 158 无头验收通过组合输入、中文管理员初始化与重登、创建普通用户以及普通用户登录。「张三」「李四」在 Canvas 中完整显示。「张𠮷」可创建及登录，内置字体缺少 `𠮷`（U+20BB7），Canvas 输入框、用户列表及登录状态显示为空框。正式服务已于 2026-12-08 升级到提交 `4a78866`（`nasd` sha256 `6e5149a9…`），局域网地址 `http://192.168.8.170:8080/` 可用；升级前状态与数据已备份到 `/var/backups/rust-nas/20261208-090031-4a78866`。 [认证规则](DECISIONS.md#d011认证与会话) [浏览器验收](../acceptance/m2-chinese-username-ntQelZ/browser/canvas-findings.md)
-   [x] 首次初始化、创建用户与修改密码均取消密码字符数下限和上限。API 回归覆盖单字符密码、129 字符密码、空密码和纯空白密码。无头 Chrome 验证了单字符初始化与登录，以及 129 字符改密与重新登录。2026-12-07 部署至 NAS 正式服务，局域网首页和健康接口返回 200。 [认证规则](DECISIONS.md#d011认证与会话) [验收结果](../acceptance/m2-password-159hJD/browser-result.json)
-   [x] 审计手动清理。管理员可一键清理全部审计记录，操作本身写入审计。 [验收记录](TECH_STACK.md#810-行内无障碍按钮与无头验收2026-12-07)
-   [x] 可信代理支持 CIDR。`NASD_TRUSTED_PROXIES` 接受 IP 与网段，`X-Forwarded-For` 仅从可信对端自右向左取值。 [验收记录](TECH_STACK.md#810-行内无障碍按钮与无头验收2026-12-07)

2026-12-07 在 NAS release 上通过：匿名访问用户、审计、任务和服务状态均为 401；只读用户列用户与建用户均为 403；管理员查询 `systemd-journald.service` 得到真实 `active/running`；缺失 unit 404、非法 unit 422；直接向特权 Socket 发送 `run_command` 与 `--help` 均得到 `invalid_request`；任务 SSE 收到 3 个状态事件并最终 succeeded。 [M2 验收记录](TECH_STACK.md#86-m2-验收汇总) [原始日志](../acceptance/m2-security/smoke-security.log) 同日补全会话列表/撤销、改密、用户禁用/角色/删除与持久化限速；nas-api 16 个单测与真实 HTTP 冒烟通过。 [补全记录](TECH_STACK.md#87-账户与会话管理补全2026-12-07) 同日晚完成 GPUI 首次初始化/登录/登出页面，密码遮罩、Tab/Enter、会话保持与移动视口通过 Chrome 验收。 [页面验收](TECH_STACK.md#88-gpui-登录与初始化页面2026-12-07) 同日经授权执行系统安装：`nas-privd` root、`nasd` 使用 `nasd` 用户，Socket `root:nasd 0660`，root 自身也被拒绝，服务未 enable 且验收后停止。 [安装验收](../acceptance/m2-security/installed-verification.log)

同日补全任务恢复、审计保留（`NASD_AUDIT_RETENTION_DAYS`）、可信代理真实 IP（`NASD_TRUSTED_PROXIES`）以及任务、账户、用户、审计四个页面，SSE 断线后自动重连并重新同步；Chrome 158 CDP 完整流程通过，密码遮罩字形缺陷（内置字体缺 U+25CF）已改用 `•` 修复。 [补全记录](TECH_STACK.md#89-任务恢复审计保留与页面补全2026-12-07) [验收结果](../acceptance/m2-ui-20261207/final/result.json)

同日晚再次补强：可信代理升级为 CIDR、新增 `POST /api/v1/audit/prune`、用户创建表单、行内操作独立原生按钮，并首次以 Chrome 158 **无头模式**（`--headless=new`）跑完整个流程（初始化 → 登录 → 任务 → SSE 重连 → 会话撤销 → 用户增删改 → 审计清理 → 改密重登）。 [补强记录](TECH_STACK.md#810-行内无障碍按钮与无头验收2026-12-07) [验收结果](../acceptance/m3-ui-20261207/headless-full/result.json)

验收：

-   [x] 未登录无法访问管理 API。
-   [x] 普通用户不能执行管理员操作。
-   [x] 特权助手不接受任意命令字符串。
-   [x] 操作审计可追踪。
-   [x] 服务进程不以 root 运行，特权助手独立运行。验收环境以普通用户同时运行两个独立进程；部署草案规定 `nasd` 使用 `nasd` 用户、`nas-privd` 使用 root，安装需另行授权。

## M3：仪表盘与系统监控

任务：

-   [x] 概览展示真实 CPU 使用率、内存与交换空间、1/5/15 分钟负载，以及主机名、Linux 内核和运行时间。2026-12-08 通过无头 Chrome 首屏、键盘刷新和窄屏触控验收。正式服务部署待授权。 [技术说明](TECH_STACK.md#10-仪表盘与系统监控m3) [验收记录](../acceptance/m3-dashboard-20261208/browser/result.json)
-   [x] 磁盘容量和 I/O。显示本地块设备挂载的总量、已用与可用，以及逐设备读写速率。
-   [x] 网卡状态和吞吐。显示链路状态及接收、发送速率。
-   [x] 温度。显示 Linux hwmon 传感器读数，无有效读数时说明状态。
-   [x] systemd 关键服务状态。通过只读特权接口获取状态，区分运行、停止、未安装与不可查询。
-   [x] GPUI 图表组件和实时状态组件。概览桌面双列、窄屏单列，CPU 与内存趋势展示最近 30 个样本。
-   [x] SSE 实时推送与断线重连。每次连接推送完整快照，离开概览或登出关闭订阅。

验收：

-   [x] 指标与 NAS 内核数据和 systemd 状态核对一致。
-   [x] 采集频率可控。默认 5 秒，可配置为 2 到 60 秒。NAS 上用 2 秒配置核对了连续 SSE 快照。
-   [x] SSE 断线后能够恢复。重启临时服务后，Chrome 原页面重新订阅并收到新快照。
-   [x] 空闲监控开销可接受。关闭指标连接后 10 秒内临时进程的 CPU 时间没有增加。

2026-12-08 完成 M3，工作区检查、release 构建、NAS 核对与无头 Chrome 回归均通过。同日经授权部署到正式服务（提交 `a0573b4`，`nasd` sha256 `a6888d5b…`），局域网首页与新 wasm 可用，匿名指标接口与指标流均为 401；备份在 `/var/backups/rust-nas/20261208-094233-a0573b4`。升级前旧版 `nasd` 停止阶段触发 15 秒超时，新版带活跃指标 SSE 时 24 毫秒内完成停止。 [技术说明](TECH_STACK.md#10-仪表盘与系统监控m3) [最终验收](../acceptance/m3-final-20261208/ACCEPTANCE.md)

## M4：文件中心

任务：

-   [x] 共享根目录配置。`NASD_FILES_ROOT`，安装脚本创建 `/data/files` 并归 `nasd`；未配置时文件接口返回 503。
-   [x] 目录浏览、分页、排序。名称/大小/时间排序，每页 100 项，本地块设备外的条目照常展示。
-   [x] 文件上传、下载。分片上传（4 MiB/片）与流式下载，均不整体载入内存。
-   [x] 重命名、移动、复制、新建目录和删除。删除进入回收站，可恢复或彻底删除。
-   [x] 文件预览基础能力。文本预览最多 64 KiB，二进制给出说明。
-   [x] 浏览器文件选择与拖放。复用已有 File API 适配，拖放与选择进入同一上传流程。
-   [x] 上传进度、取消和错误恢复。按已接收字节计算进度；取消删除临时文件；偏移不一致返回 409。
-   [x] 回收站策略。根目录内 `.nas-trash`，保留原路径元数据，支持列出、恢复、彻底删除。
-   [x] 路径穿越和符号链接安全测试。拒绝 `..`、绝对前缀被剥为根内路径、逐级拒绝符号链接。

2026-12-08 服务端端到端与无头 Chrome 验收通过；自动化按钮激活存在缺口，见验收报告。正式服务部署待授权。

验收：

-   [x] 只能访问授权根目录。
-   [x] 大文件不整体载入内存。64 MiB 上传期间常驻内存零增长。
-   [x] 上传中断不会留下伪装成完整文件的目标文件。临时文件在提交前不可见，取消即删除。
-   [x] 越权和路径逃逸测试通过。

## M5：存储中心

任务：

-   [x] 块设备识别。读取 `/sys/block`，跳过 loop/ram/zram/dm-/md；无效设备名在 API 与特权助手两侧都会拒绝。
-   [x] 型号、容量、序列号和总线信息。型号改用 udev `ID_MODEL_ENC`，避免 sysfs 的 16 字符截断；总线来自 udev `ID_BUS`。
-   [x] SMART / NVMe 健康信息。`nasd` 通过 `nas-privd` 执行固定参数的 smartctl，10 秒超时并杀子进程；兼容 `smartctl.messages` 嵌套说明。
-   [x] 分区、文件系统、UUID 和挂载点展示。UUID/文件系统优先取自 `/run/udev/data`，因此在 `PrivateDevices=yes` 下仍准确。
-   [x] XFS 容量和使用率展示。存储页复用指标接口的 `statvfs` 结果，与 `df` 逐项一致。
-   [x] 挂载状态和受控挂载管理。挂载固定到 `/data/mnt/<名称>`，文件系统白名单、空目录校验、`nosuid,nodev`、失败回滚与挂载表核对；卸载不做惰性卸载。
-   [x] 高风险磁盘操作的交互和安全方案设计。分区/格式化只写设计，不提供入口。 [设计](STORAGE.md)

2026-12-08 完成 M5 服务端与界面验收：API 与 `lsblk`/udev/`df`/`smartctl` 的 33 个字段一致，挂载参数校验、失败路径、RBAC 与审计通过；无头 Chrome 验证存储页渲染与 SMART 查询。真实挂载成功路径与 SMART 真实健康值需要以 root 部署后在正式服务核对。正式部署待授权。 [验收](../acceptance/m5-storage-20261208/ACCEPTANCE.md) [技术说明](STORAGE.md) [部署与回滚清单](DEPLOYMENT.md)

验收：

-   [x] 只读信息准确。与 `lsblk -J -b`、`/run/udev/data`、`df -B1`、`smartctl -j` 逐字段核对一致。
-   [x] 设备身份显示清晰，避免选错盘。设备名、型号、序列号、容量、总线、分区与挂载点同时展示。
-   [x] 危险操作不会被普通 API 请求隐式触发。挂载/卸载是独立方法 + 二次确认；分区/格式化未实现，仅设计。
-   [x] 所有特权操作可审计。API 审计 `storage.mount`/`storage.unmount`，privd 在 journald 记录操作与结果。

## M6：用户、权限与共享

2026-12-08 完成并实测：Samba 4.25.1 安装启用，受管 Linux/SMB 账号、共享组、共享 CRUD、`testparm` 校验与真实 SMB 读写/ACL 均通过验收。正式服务未部署。

任务：

-   [x] 本地用户和用户组管理。仅管理带标记的 nologin 账号与 `nas-smb-*` 组；普通系统账号只读展示。
-   [x] Web RBAC。共享与账号写接口仅管理员，失败审计完整。
-   [x] POSIX 权限和 ACL 展示/管理。共享根非递归 ACL，要求 root 拥有且祖先目录不可被组/其他用户改名。
-   [x] Samba 共享创建、修改和删除。候选配置在完整 `smb.conf` 下通过 `testparm` 后原子替换，reload 失败回滚。
-   [x] SMB 用户权限映射。`valid users = user, +group`；锁定同步禁用 SMB 登录。
-   [x] Samba 服务状态和日志。状态来自 systemd，日志经特权助手读取 journald。
-   [ ] NFS 支持（在 SMB 稳定后）。按计划留到后续。

验收：

-   [x] 共享路径和访问权限准确。授权用户读写、未授权用户 ACCESS_DENIED、只读共享拒绝写入。
-   [x] 权限变更有审计记录。`share.*`、`linux_user.*`、`linux_group.*`、`samba.password`、`share.acl`。
-   [x] 未授权用户不能访问共享。
-   [x] Samba 配置变更前校验，失败时不覆盖有效配置（代码路径；线上未故意破坏）。

## M7：应用中心（已取消）

2026-12-08 用户明确决定：**完全不需要 Docker，也不在 NAS 上运行容器化应用**。
因此 M7「应用中心」**取消，不再实现**，不作为待办、顺延或后续规划；后续里程碑编号保持
M8、M9 不变。

## M8：网络中心

2026-12-08 完成（[设计与边界](NETWORK.md)）。只读展示（网卡/地址/路由/DNS/连接计数、networkd 配置列表、nftables 摘要、DAE/Mihomo/Magpie 白名单状态）、受限候选事务（备份、原子替换、reload+reconfigure 核对、120 秒 systemd 定时器自动回滚、管理接口/默认路由/loopback 保护）与网络页全部实现并验收。候选应用只在 `ip netns` + 独立 systemd-networkd 中验证，未触碰正式 networkd 与防火墙。

任务：

-   [x] 网卡、地址、路由和 DNS 展示。
-   [x] systemd-networkd 配置读取。
-   [x] 候选配置生成和校验。
-   [x] 网络配置临时回滚机制。
-   [x] nftables 状态只读展示（写操作另行设计）。
-   [x] DAE、Mihomo、Magpie 等已安装网络服务状态管理。

验收：

-   远程管理连接不会因未确认配置而永久失联。
-   网络变更失败自动恢复。
-   配置变更有审计。
-   不默认开放公网端口。

## M9：产品化与稳定性

任务：

-   [x] 完整 GPUI 设计系统：颜色/间距/圆角/动效令牌集中到 `theme.rs`，页面不再散落语义色；
      组件与页面样式规范见 `UI.md`，并完成存储/共享/网络/文件页的视觉统一。
-   [x] 深色/浅色主题：浅色/深色/跟随系统，localStorage 持久化，刷新保留。
-   [x] 响应式布局与触控体验：窄屏布局、可换行导航、最小触控高度、200% 缩放复验。
-   [x] 动画和减少动态效果设置：通知面板短动效；跟随系统/减少/允许三态，减少时直接落终态。
-   [x] 通知、任务中心和日志中心：会话内通知中心与未读计数；任务状态筛选与汇总；
      审计失败筛选；`nasd`/`nas-privd` 运行日志只读查看。
-   [x] 安装、升级、卸载和故障恢复文档：`DEPLOYMENT.md` 覆盖 M4–M8、升级、卸载、回滚与网络演练。
-   [x] 安全审查、压力测试和长时间运行测试：`SECURITY_REVIEW.md`；6 分钟持续压力（RSS 稳定、p95 达标）
      与服务重启一致性验收见 `acceptance/m9-20261208/`。多天长期运行与 TLS/外部扫描仍需部署后观察。
-   [x] 浏览器兼容矩阵和已知限制文档：`BROWSER.md`。

验收：

-   日常 NAS 管理主要流程可通过 Web 完成。
-   服务重启后状态一致。
-   错误提示清晰且可定位。
-   长时间运行无明显内存泄漏或任务堆积。
-   所有已实现功能有自动化测试或明确的手工验收步骤。

## 进度记录模板

每次完成任务后更新：

  阶段   状态     完成日期   说明
  ------ -------- ---------- -------------------
  M0     已完成   2026-12-07 GPUI Web 技术验证及最终浏览器回归通过
  M1     已完成   2026-12-07 工程骨架、健康 API、SQLite、日志、构建流程与 systemd 草案通过验收
  M2     已完成   2026-12-07 安全底座：会话、RBAC、审计、任务/SSE、特权助手与只读服务查询；行内无障碍按钮、用户创建表单、审计手动清理、可信代理 CIDR 与无头验收补强
  M3     已完成   2026-12-08 概览、磁盘、网卡、温度、关键服务、图表及 SSE 恢复通过验收
  M4     已完成   2026-12-08 文件中心：浏览/分页/排序、分片上传、下载、预览、回收站与安全校验通过
  M5     已完成   2026-12-08 存储中心：磁盘/分区/UUID/容量、SMART 经特权助手、受控挂载与安全设计；正式部署待授权
  M6     已完成   2026-12-08 14:36 已部署（`72646c9`，`_sqlx_migrations` 6 条含 0006 shares）；受管账号/共享/ACL 与真实 SMB 读写通过验收
  M7     已取消   2026-12-08 用户明确不需要 Docker/容器化应用；编号保留，M8/M9 不变
  M8     已完成   2026-12-08 只读网络中心、候选事务与自动回滚（netns 验收）；正式服务已部署后续构建（见部署状态）
  M9     已完成   2026-12-08 设计令牌与主题、通知中心、任务/审计/日志、运维与安全文档、6 分钟压力与重启验收；TLS 与多天长期运行待部署后验证

### 部署状态（2026-12-08 19:20 实际核对）

- **2026-12-08 14:36 首次部署 M6（`72646c9`，M6 + M8 只读块）**：备份
  `/var/backups/rust-nas/20261208-143526-m6-deploy`；`nasd` sha256
  `8dab6035bc666be4bc84c535e8aa88c6d463fe15fbf5b31d8921e32a1836d25d`，`nas-privd`
  `1617cffdfaef616af368552b441c864c7ef221a6c973a9a23c7ec88b77a6aaed`；服务于 14:40 启动；
  `_sqlx_migrations` 由 5 条增至 **6 条**（新增 `6:shares`），`shares` 表已建；
  OpenAPI 已出现 `/api/v1/shares`、`/api/v1/linux-users`，匿名 401。
- **2026-12-08 16:15 实测当前正式服务**（按实测记录，不沿用口头版本）：`nasd` sha256
  `ef32303a…`、`nas-privd` `7bf192e3…`、前端 `nas-web-ba157f80f33bf8f0_bg.wasm`；
  OpenAPI 56 条路由；`_sqlx_migrations` 6 条且 `shares` 表存在；health 200。
  该构建包含 M8 全部、M9、macOS UI 与统一动效，并**包含** `/network/networkd/preview|apply`
  等写路由（匿名 401，管理员 + `x-nas-confirm` + 审计 + 120 秒回滚）。若要求正式环境永久只读，
  必须部署带只读开关的构建并复核 404（见 D025）；在此之前不应声称写路径不存在。
- 此前记录的“M3 `a0573b4`、`_sqlx_migrations` 5 条”已过期；13:07 的未授权 M6 部署与回滚记录保留为历史。
- **2026-12-08 15:00 部署 M8+M9**：代码 `8611cc5`，备份 `20261208-150035-m8m9`，`_sqlx_migrations` 6 条（含 `0006_shares`，`shares` 表存在）；
  health 200、新路由 401、wasm `nas-web-6d90a6653eab68ba_bg.wasm` 200，无回滚。
- **2026-12-08 15:13 部署界面统一**：代码 `fc4fc9f` + UI 文档 `f77fd1b`，备份 `20261208-151343-m8m9`，
  `_sqlx_migrations` 6 条（含 `0006_shares`，`shares` 表存在）；health 200、wasm `nas-web-81fca93914e910bb_bg.wasm` 200，8080 页面可渲染，无回滚。
- **2026-12-08 15:29 部署 macOS 风格 UI**：代码 `b602b55`、UI 规范 `1678bd9`，备份
  `20261208-152938-m8m9`，`_sqlx_migrations` 6 条（含 `0006_shares`，`shares` 表存在）；health 200、wasm `nas-web-5d87247c32a606a2_bg.wasm` 200，
  8080 页面可渲染，无回滚。
- **2026-12-08 15:43 部署统一动效**：代码 `befbf3e`、动效规范/验收 `32400a9`，备份
  `20261208-154302-m8m9`，`_sqlx_migrations` 6 条（含 `0006_shares`，`shares` 表存在）；health 200、wasm `nas-web-ba157f80f33bf8f0_bg.wasm` 200，无回滚。
- 当前正式服务包含 M8 全部、M9、macOS 风格界面与统一动效（页面转场、侧栏滑动、卡片 stagger、
  数字滚动、柱状生长、骨架高光、Toast、执行脉冲、减少动效降级）；`nasd` sha256 `ef32303a…`、
  `nas-privd` `7bf192e3…`。后续升级仍需用户明确授权，并按里程碑部署。

- **2026-12-08 18:29 部署 `f68ad86`（第二批动效 + 移动端字段切换修复）**：备份
  `/var/backups/rust-nas/20261208-182957-f68ad86`；前端 index.html sha256
  `352dd1106962a4b05f5f996689038368c276579efdf1f6d5372c390f691c7baf`，
  wasm `nas-web-c0c67dd1d703aa2d_bg.wasm`（18:29 落地 `/usr/share/rust-nas/web/`）；
  `_sqlx_migrations` **6 条**（备份 `migrations-before.txt` 记录为 6，部署未新增迁移）；
  `nasd` sha256 `ecf7edfb934f3dccbf3d766fe0c97da026081b3184b1551ae3eb435d63420c42`，
  `nas-privd` sha256 `7bf192e3b0d0e236c43d85d1f1967c22a816b2e7d3c85f5ae758742bafe508d0`；
  服务于 18:30 启动，active + enabled；无回滚。
  该次备份的 `web/` 保存的是**部署前**的 `nas-web-214762a40c0cf3a2_bg.wasm`，
  即 `f68ad86` 只改动前端（`index.html`/`app.rs`/`dashboard.rs`/`motion.rs`/
  `platform/mod.rs`），后端二进制与 `f68ad86` 之前一致。
- **2026-12-08 19:01 补 `AF_NETLINK` 修复网络页 503**（代码提交 `539da60`，见 D026）：
  备份 `/var/backups/rust-nas/20261208-190145-af-netlink`；仅替换
  `/etc/systemd/system/nasd.service` 的 `RestrictAddressFamilies`
  （`AF_UNIX AF_INET AF_INET6` → `AF_UNIX AF_INET AF_INET6 AF_NETLINK`）并重启，
  **二进制与前端未变**。修复后匿名 `GET /api/v1/network/overview` 返回 **401**（此前 503），
  登录后返回 200 且含真实网卡数据。
- 截至 2026-12-08 19:20 实测：8080 仍下发 index.html `352dd110…` 与
  `nas-web-c0c67dd1d703aa2d_bg.wasm`，`nasd`/`nas-privd` sha256 同上；
  `systemctl show nasd -p RestrictAddressFamilies` = `AF_INET AF_INET6 AF_NETLINK AF_UNIX`；
  `systemctl is-active nasd` = active、`is-enabled` = enabled；`_sqlx_migrations` 6 条。
  后续升级仍需用户明确授权，并按里程碑部署。
