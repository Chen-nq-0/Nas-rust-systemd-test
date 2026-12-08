# DECISIONS --- Rust NAS 已确定决策

本文记录已经确认的产品和技术决定。除非用户明确要求修改，否则 Agent
不得擅自改变。

## D001：操作系统基线

**决定：** 使用现有 Arch Linux 安装作为 NAS 系统基础。

已确定的系统组件：

-   systemd。
-   GRUB。
-   XFS。
-   systemd-networkd。
-   OpenSSH。
-   GNU Coreutils。

**原因：** 基础 Arch 系统已经安装完成，不再重新讨论发行版选择。

**约束：** 不得擅自迁移到 Debian、Gentoo、NixOS
或其他发行版；不得擅自重分区、格式化或更改现有挂载方案。

## D002：全 Rust 应用代码

**决定：** 前端、后端和业务逻辑全部使用 Rust。

**约束：**

-   前端使用 GPUI Web。
-   浏览器端编译为 WebAssembly。
-   后端使用 Axum + Tokio。
-   共享 API 类型使用 Rust crate。
-   不使用 React、Vue、Leptos、TypeScript 或 JavaScript UI 框架。
-   不使用 Node.js、npm、pnpm、Vite、Webpack 或 esbuild。
-   HTML、CSS、SVG、字体和浏览器自动生成的 WASM glue code 可以作为必要
    Web 资源；不得在其中编写业务逻辑。

## D003：GPUI Web 是唯一前端方向

**决定：** 使用 GPUI Web，而不是传统 DOM UI 框架。

**产品方向：** 功能完整性参考成熟 NAS
产品，交互和视觉追求精致、流畅、桌面级体验。

**风险控制：** GPUI Web 先通过独立技术验证，再投入完整产品开发。GPUI
上游、平台 crate 和 Web crate 必须固定到同一来源和 revision。

## D004：mise 统一管理所有语言环境

**决定：** mise 是项目语言环境、编译器、SDK
和开发工具版本的统一管理入口。

**约束：**

-   Rust toolchain、Cargo、WASM 构建工具、Trunk（如使用）等通过 mise
    管理并固定版本。
-   未来需要的其他语言运行时也由 mise 管理。
-   pacman 仅管理系统库、原生依赖、系统服务和硬件管理工具。
-   本地与 CI 使用同一份 `mise.toml`。

## D005：单机模块化单体

**决定：** 使用单机模块化单体，不采用微服务集群。

**约束：**

-   `nasd` 作为非 root 主服务。
-   `nas-privd` 作为独立 root 特权助手。
-   SQLite 保存应用配置和元数据。
-   长任务进入后台任务系统。
-   通过 REST API + SSE 通信。

## D006：特权操作隔离

**决定：** 不允许 Web 主服务直接以 root 运行。

**约束：**

-   `nasd` 不提供任意命令执行能力。
-   `nas-privd` 只提供强类型、有限范围的系统操作。
-   所有高风险操作需要授权、校验和审计。
-   网络配置变更必须有自动回滚机制。

## D007：文件系统和网络管理

**决定：**

-   数据文件系统以 XFS 为基线。
-   网络配置以 systemd-networkd 为权威来源。
-   防火墙使用 nftables。
-   文件共享通过 Samba/NFS 等成熟服务实现。

不得擅自把 XFS 改成 Btrfs，也不得将 Btrfs 快照作为本项目基础能力。

## D008：明确排除的产品功能

以下项目明确不做：

-   远程访问、VPN、异地组网和穿透集成。
-   WireGuard、Tailscale、EasyTier 等远程接入。
-   Jellyfin 等媒体服务的一键部署和媒体中心。
-   照片/视频媒体库、索引和转码。
-   磁盘加密管理。
-   Restic、备份中心、备份计划、备份仓库和恢复中心。
-   云账户、云端控制服务和强制 SaaS 依赖。
-   Kubernetes 和分布式集群管理。

网络配置变更所需的临时配置副本只用于自动回滚，不属于备份产品。

## D009：成熟系统组件优先

**决定：** 不重复实现 Linux 已经成熟的基础设施。

-   SMB 使用 Samba。
-   NFS 使用系统 NFS 服务。
-   容器使用 Docker Engine + Compose。
-   磁盘健康使用 smartmontools / nvme-cli。
-   系统服务使用 systemd。
-   网络使用 systemd-networkd 和 nftables。

Rust NAS
负责统一管理、配置校验、权限控制和可视化，不重写这些底层协议或引擎。

## D010：项目文档分离

**决定：** `AGENTS.md` 不放在 `rust-nas/` 项目目录内。

项目知识分为独立文档：

-   `PRODUCT.md`
-   `ARCHITECTURE.md`
-   `TECH_STACK.md`
-   `ROADMAP.md`
-   `DECISIONS.md`

`AGENTS.md` 作为独立 Agent 行为规范保存。每次启动 Agent
时，必须明确告知其文件实际位置并确保可读取。

## D011：认证与会话

-   管理员密码使用 Argon2id 哈希，采用库默认的内存与迭代参数，不自行降低强度。
-   首次初始化、创建用户与修改密码均取消密码字符数限制。空密码和纯空白密码仍被拒绝，HTTP 请求体大小限制照常生效。
-   Web 用户名允许汉字及中英混排。含汉字时允许 2–32 个字符，以覆盖「张三」「李四」等常见双字姓名；纯 ASCII 保持 3–32 个字符，延续已有账号规则。首字符须为汉字、英文字母或 ASCII 数字，后续还可使用 `.`、`-`、`_`。
-   首次初始化与管理员创建用户均先去除用户名首尾空白，再调用同一个 `validate_username`，让两个创建入口的字符、长度规则及错误提示保持一致。登录沿用现有账号查找方式，已有 ASCII 账号仍可忽略 ASCII 大小写登录。
-   会话采用服务端不透明随机令牌，不签发 JWT：NAS 需要立即撤销会话，且不引入签名密钥轮换问题。数据库只保存令牌摘要。
-   首次初始化只能创建一名管理员，由 `system_state` 单行记录保证幂等；后续增删用户走 RBAC 管理流程。
-   Cookie 会话加同源 `Origin` 校验，覆盖浏览器 CSRF 面；非浏览器客户端不受影响。
-   登录失败限速按用户名与来源地址计数，5 次/5 分钟，计数持久化在 SQLite，重启后仍然生效；多实例共享同一数据库时同样有效。
-   用户可查看并撤销自己的会话，改密会撤销其他会话；管理员可禁用/删除用户，但不能禁用或删除自己，也不能移除最后一名启用的管理员。
-   会话 Cookie 默认不设置 `Secure`，仅当请求明确来自 HTTPS 反向代理时设置；直接 HTTP 局域网部署保持可用。

## D012：特权助手与系统账号

-   `nasd` 使用静态 `nasd` 用户/组运行，不再使用 `DynamicUser`，以便稳定匹配 Socket 归属与对端 UID。
-   `nas-privd` 以 root 运行但只暴露强类型 RPC：`ping` 与只读 `service_status`。协议没有任意命令、Shell 或路径参数。
-   特权 Socket 仅允许 `NAS_PRIVD_ALLOWED_UID` 指定的 UID；设置 `NAS_PRIVD_SOCKET_GID` 时归属 root:nasd、权限 0660，否则 0600 且只允许同 UID。
-   systemd 查询使用固定路径、固定参数数组、5 秒超时和输出上限；unit 名称严格校验，避免参数注入。
-   2026-12-07 已授权安装：系统用户 `nasd`、两个 unit 与配置已落盘，服务 disabled 且验收后停止；未设置开机自启。当日后续的升级与局域网监听状态见 D016。
-   高风险写操作（挂载、网络、服务启停）尚未实现；后续必须逐项设计确认、审计与回滚，不能扩展为通用命令执行。

## D013：任务恢复、审计保留与可信代理

-   进程启动时把残留的 `running/queued` 任务置为 `failed` 并写 `job.recover` 审计：单机 NAS 不会跨重启续跑内存中的任务，宁可明确失败也不伪造进行中状态。
-   审计保留默认 90 天，可用 `NASD_AUDIT_RETENTION_DAYS` 调整（最小 1）；启动时与每 24 小时清理，避免审计表无限增长。
-   `X-Forwarded-For` 仅在直连对端属于 `NASD_TRUSTED_PROXIES` 时解析，并从右向左取第一个非可信地址；未配置时完全忽略该头，防止伪造来源绕过登录限速或污染审计。
-   浏览器验收使用 CDP 驱动 Chrome 1280×800 窗口：Canvas/WebGL2、输入、SSE 与截图均可自动化。无头模式（`--headless=new`）已于 2026-12-07 完成完整复验并通过，此后作为日常回归的首选方式，有头模式保留用于人工观察。
-   `NASD_TRUSTED_PROXIES` 接受 IP 与 CIDR 网段（`ipnet`）：反向代理常以整个网段出现，逐 IP 维护不现实；裸 IP 仍按 `/32` 兼容。

## D014：行内操作必须是原生 DOM 按钮

-   Canvas 绘制无法被读屏与键盘直接触达，因此每个行内操作（任务取消、会话撤销、用户禁用/角色/删除、审计清理）都在 `#nas-row-actions` 中生成真实 `<button>`，由 `position_row_action` 与 Canvas 矩形对齐。
-   按钮键使用稳定标识（任务 id、会话 id、用户名）而不是行序号：列表顺序会随 SSE 更新变化，用序号会让键盘用户在更新瞬间点到别的对象。
-   点击与键盘 Enter 走同一条 `PlatformEvent::RowAction` 通道，保证两条路径行为一致，避免出现“鼠标能点、键盘不能点”的分叉实现。

## D015：审计清理保留手动入口

-   自动保留策略（默认 90 天）只能按时间回收，遇到需要立即清空敏感记录的场景不够用，因此提供 `POST /api/v1/audit/prune` 与页面按钮。
-   手动清理本身写入 `audit.prune` 审计（操作者、来源 IP、删除条数），确保“删除审计”这一动作同样可追溯；接口仅管理员可用。

## D016：系统安装升级与局域网访问

-   2026-12-07 首次把系统安装升级到最新 release（`nasd` sha `cde1f5c9…`、前端 `nas-web-b00e0853d5d6fe54`）。此前 `/usr/lib/rust-nas` 与 `/usr/share/rust-nas/web` 停留在 21:42/21:35 的早期构建，缺少首次初始化与登录页，局域网访问时看不到“创建管理员”入口——症状是页面能打开、`auth/status` 返回 `initialized:false`，但界面上没有任何引导。
-   升级前完整备份到 `/var/backups/rust-nas/<时间戳>`（二进制、前端、两个 unit、`/etc/rust-nas`，其中 env 备份已收紧为 root 可读）。回滚方式为覆盖回原位并重启 `nasd`/`nas-privd`。
-   `deploy/install.sh` 只安装、不启动、不 enable；升级后仍需手工 `systemctl restart`。已存在的 `nasd.env`/`privd.env` 不会被覆盖，端口与库路径等配置因此天然保留，不需要在升级时重新设置。
-   2026-12-07 决定开放局域网监听：`NASD_LISTEN=0.0.0.0:8080`，原文件备份为 `nasd.env.bak-20261207-234000`。管理员由用户在首次初始化页面自行创建，服务端不内置默认账号。
-   服务仍为 `disabled`，NAS 重启后不会自动拉起；开放开机自启需要另行决策。
-   当前为明文 HTTP：局域网内密码与会话 Cookie 可被嗅探，在接入 HTTPS 反向代理或自签证书之前，不要跨不可信网段使用该端口。

## D018：文件中心的根目录与安全边界

-   文件中心只暴露 `NASD_FILES_ROOT` 下的内容；未配置时接口返回 503，避免出现“看起来可用但没有授权根目录”的中间态。
-   符号链接一律不跟随、不展示为可进入的目录：逐级 `lstat` 判定，任何一级是链接即返回 422。代价是用户无法经文件中心删除符号链接本身，这是有意的保守取舍。
-   删除一律进入根目录内的 `.nas-trash` 并记录原始路径，默认不提供直接永久删除文件的入口；回收站条目可恢复或彻底删除。
-   上传采用显式分片会话而非一次性请求：进度可计算、可取消、失败可续传，且提交前目标文件不可见；临时文件与目标同盘以获得原子重命名。
-   跨设备移动返回明确错误并要求改用复制，不做隐式“复制+删除”，以免在失败时出现半完成状态。

## D019：存储特权边界与受控挂载

-   `nasd` 继续以 `PrivateDevices=yes`、空 capability 运行，不直接访问块设备。只读清单因此改用
    `/sys/block`、`/proc/self/mountinfo` 与 `/run/udev/data`（UUID、文件系统、完整型号），
    不依赖 `/dev/disk/by-uuid`。
-   SMART 查询经 `nas-privd` 执行固定参数数组的 `/usr/bin/smartctl`，10 秒超时并杀掉子进程；
    只有未配置特权助手的本地开发环境允许 `nasd` 直接调用。`nas-privd` 因此增加
    `CAP_SYS_ADMIN`、`CAP_SYS_RAWIO` 并关闭 `PrivateDevices`，这是特权助手职责范围内的最小扩展。
-   受控挂载只允许 `/data/mnt/<名称>`，文件系统限 `xfs`/`ext4`/`btrfs`/`vfat`/`exfat`，
    挂载参数固定 `nosuid,nodev`；挂载点必须为空，已挂载目标与设备一律拒绝，不做“先卸载再挂载”。
    挂载成功后核对 `/proc/self/mounts`，失败自动回滚卸载；卸载不使用惰性卸载。
-   privd 以 `ReadWritePaths=/data/mnt` 作为唯一可写路径；挂载不写入 `/etc/fstab`，重启后需手动挂载，
    自动挂载留待单独设计。
-   分区与格式化只完成交互和安全设计（见 `docs/STORAGE.md`），不实现、不暴露 API；实现前需要单独评审。

## 修改决策的流程

如果确实需要修改上述决定：

1.  说明原决定和修改原因。
2.  说明对代码、数据、部署和维护的影响。
3.  提供迁移路径和回滚方案。
4.  等待用户确认。
5.  更新本文件及相关产品/架构/技术文档。

不得仅因为某个依赖或 Agent 更偏好另一种技术，就自行改变已确认的决策。
