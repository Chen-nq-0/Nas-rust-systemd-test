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
-   不引入容器运行时：M7「应用中心」已取消，不使用 Docker 或 Compose（见 D022）。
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

## D020：Samba 账号、共享配置与 ACL 边界

-   面板只管理自己创建的账号：`useradd -M -U -s /usr/bin/nologin -c "Rust NAS SMB account"`，普通系统账号只读展示。删除账号先撤销 Samba 账号，再删除 Linux 账号，保留文件。
-   SMB 密码只经 stdin 传给 `smbpasswd`；锁定/解锁通过 `smbpasswd -d/-e` 同步 SMB 登录，Linux 口令不参与 NAS 登录。
-   共享组统一使用 `nas-smb-` 前缀；共享配置以 `valid users = user, +group` 渲染，至少一个成员。
-   共享写入必须用完整 `smb.conf`（include 指向候选文件）通过 `testparm`，随后原子替换 include；reload 失败恢复旧配置并重新加载，无法确认时返回“待确认”而不是假成功。
-   共享根 ACL 非递归，只允许已配置共享的根目录；要求 root 拥有、其他用户不可写、祖先目录不可被组/其他用户改名。
-   `smb.conf` 默认只监听本机；启用局域网访问需要管理员填写已核对的 LAN 接口，不自动开放全部网卡。
-   账号工具（useradd/usermod/userdel/groupadd/groupdel）通过 `systemd-run` 短生命周期单元获得 `/etc` 写权限，常驻特权助手只保留 Samba 配置与数据目录写权限。

## D021：M6 收尾的 API 语义（创建冲突、删除不存在、ACL 权限写法）

验收脚本暴露出三处“接口能跑但语义含糊”的位置，按“不掩盖误操作”的原则统一：

-   创建受管账号/组前先核对同名对象，已存在则返回 `409` 与“同名受管账号/组已存在”。
    保留 `nas-privd` 内部幂等（`useradd`/`groupadd` 成功后重试仍成功），使网络重试不会把
    已完成的操作变成错误；面向用户的 API 则明确区分“新建”与“已存在”。
-   删除不存在的共享返回 `404`（“共享不存在或已被删除”），不再对空操作回 `204`。
    删除共享依然只移除配置、保留目录，绝不隐式删除用户数据。
-   ACL 权限同时接受 `rwx` 与 POSIX 常见写法 `r-x`：`-` 只作占位，不计入权限位，重复的
    `r`/`w`/`x` 仍然拒绝。
-   共享 404 使用领域错误（`共享不存在或已被删除`），与路由缺失的通用 404 区分，便于前端
    提示和排障。

**实现状态（2026-12-08 核对）：** 创建同名受管账号/组当前仍由特权助手幂等返回成功，API 未改成 409；
删除不存在的共享仍返回 204；ACL 校验暂只接受 `rwx`，不接受 `r-x` 占位。以上三项与本节语义仍有差距，
列入 M6 待收尾，不在 M8 中顺带修改。

## D022：M7 应用中心取消

**决定：** M7「应用中心」取消，不实现；不使用 Docker、Docker Compose 或任何容器运行时。

**理由：** 用户明确表示完全不需要 Docker，也不需要在 NAS 上运行容器化应用。保留该里程碑只会留下
永远无法验收的空壳，并反复被当成待办。

**影响：**

- `docs/ROADMAP.md` 的 M7 标记为「已取消」，M8、M9 编号保持不变。
- 产品与架构文档中不再规划应用中心、容器生命周期或 Compose 管理；不保留 Docker 占位接口、mock
  或未接线模块。
- 用户已安装的 DAE、Mihomo、Magpie 等网络服务仍由 M8 做状态展示与管理，不属于容器应用中心。
- 原始 `AGENTS.md` 中第二阶段「容器应用中心」与 M7 的描述由本决策取代；该规范文件本身未改动，
  如需要请用户确认后同步。

## D023：M8 网络配置事务与自动回滚

**决定：** networkd 变更采用受限、可回滚的事务，不提供任意文件写入或任意命令。

- 只允许 `.network` 文件，名称匹配 `^[0-9]{2}-[a-z0-9-]+\.network$`；拒绝符号链接、目录与超过 32 KiB 的内容。
- 备份写到独立目录 `/var/lib/rust-nas/network-backup/<事务 ID>/`（0600），事务状态写到
  `/var/lib/rust-nas/network-transactions/<事务 ID>.json`（0600，目录 0700）；正式配置目录只做原子替换，不收紧其权限
  （否则以 `systemd-network` 身份读取配置的 networkd 会失去访问权限）。
- 应用顺序固定为：备份 → 同目录临时文件 + fsync + rename → `networkctl reload` → 对目标接口
  `networkctl reconfigure` → 10 秒内核对内核地址。验收中发现 `reload` 本身不会重建已有接口，只有 `reconfigure`
  才会应用新地址；回滚路径同样必须 `reload + reconfigure`，否则旧配置不会生效。
- 自动回滚使用独立于 `nasd` 的 systemd 短生命周期单元：`systemd-run --on-active=120s --unit=nas-netrollback-<事务 ID>`
  执行 `nas-privd net-rollback <事务 ID>`。确认时先写确认标记再停止定时器；即使停止失败，单元也会复核标记后无操作。
- 硬保护：loopback、默认路由接口、`ip route get <管理会话 IP>` 解析到的接口一律拒绝；无法解析管理会话路由时
  失败关闭（拒绝变更），不猜测。候选必须匹配至少一个现有接口。
- 候选检查与提交都由 `nas-privd` 重新执行，`nasd` 侧的预览不能替代特权侧校验；HTTP 应用还要求
  `x-nas-confirm` 与文件名完全一致，并写审计。
- 测试模式只由 `NAS_NETWORK_TEST_ROOT`、`NAS_NETWORK_TEST_RELOAD`、`NAS_NETWORK_TEST_ROLLBACK_SECS` 等
  环境变量启用，把配置/备份/状态指向沙箱并替换 reload 命令；生产 systemd 单元不设置这些变量。
  验收在 `ip netns` + 独立 `systemd-networkd` + 真实 systemd 定时器中进行，未触碰正式 networkd 与防火墙。
- `nas-privd` 因此增加 `CAP_NET_ADMIN`、`AF_NETLINK` 与 networkd 目录的写权限；nftables 仍只读，
  防火墙写操作在另行设计回滚前不提供。
- 已知限制：正式 networkd 上的应用尚未演练（M4–M8 均未部署）。部署时必须按运维文档在可回滚窗口内验证一次
  低风险变更，并保持 SSH 备用入口。

## D024：M9 设计系统、主题、通知与运行日志

**决定：** 产品化层采用统一令牌与会话内通知，不引入新的前端框架或持久化告警系统。

- 颜色、间距、圆角与动效时长集中到 `nas-web/src/theme.rs`；页面只通过调色板函数取色，新增颜色必须先进入
  调色板。浅色/深色/跟随系统三态，动效跟随系统/减少/允许三态，保存在浏览器 localStorage，不写入 NAS 配置库。
- 系统偏好只在启动时读取一次；运行中改变系统主题不会自动切换，刷新后生效。这是当前单线程 WASM 的明确限制。
- 动效只用于通知面板的短暂进入（≤180ms），减少动效时直接落终态；不使用持续装饰动画。
- 通知中心是**会话内**通知：最多 50 条，刷新页面后清空，不冒充持久告警。任务失败、登录、共享、存储、
  网络、日志读取等关键结果会写入通知并同步到无障碍状态区；未读计数显示在导航。
- 运行日志只读：管理员可读取 `nasd.service` 与 `nas-privd.service` 最近 200 行（每行截断 400 字符），
  经 `nas-privd` 执行固定参数 `journalctl`；不提供任意 unit、任意时间范围或 shell。
- 浏览器兼容矩阵与已知限制记录在 `docs/BROWSER.md`：hash 路由、滚动后 Canvas 合成输入限制、
  行内按钮原生覆盖层不完整等均如实记录，不作为“已完成”隐藏。
- 深色主题不改变危险操作语义；危险色、成功色与警告色在深浅主题中都必须保持可辨。

## D025：迁移口径与正式环境网络只读

**决定：**

- 数据库迁移由 sqlx `migrate!` 管理，只认 `_sqlx_migrations` 表；本项目**不写 `PRAGMA user_version`**，
  该值长期为 0，不能作为迁移版本依据。所有文档、验收与部署记录统一写
  「`_sqlx_migrations` 记录数 + 目标表是否存在」（例如 6 条、含 `0006_shares`、`shares` 表存在）。
- 正式环境**保留**网络写入口但不删除，且必须满足：管理员 + `x-nas-confirm` 二次确认 + 审计 +
  硬保护（`loopback`、默认路由接口、管理会话接口）。生产机只有 `enp1s0` 与 `lo`，二者均被保护，
  因此生产上 apply 实际没有可用目标，**任何写入演练只能在 `ip netns` + 独立 networkd 中进行**；
  文档与验收不得暗示线上可以改网络。
- 构建若包含网络写路径，release 必须默认关闭（`NASD_NETWORK_WRITE` 未设置时写路由返回 404），
  部署验收必须复核 404；需要临时演练时必须显式设 `NASD_NETWORK_WRITE=1` 并限定在维护窗口/隔离环境。
- 部署记录必须以**实测**二进制 sha256、wasm 文件名、OpenAPI 路由与 `_sqlx_migrations` 为准；
  口头版本、计划版本或旧记录与实测不一致时，先报告差异，不得按旧记录覆盖文档或回退生产。

**现状（2026-12-08 16:15 实测）：** 正式服务仍运行包含网络写路由的较新构建（匿名 401），
与“永久只读”目标存在差距，需部署方确认目标版本并部署带只读开关的构建；在完成前文档如实标注。

## D026：nasd 读取 netlink 需要 AF_NETLINK

**决定：**

- `nasd` 的网络概览（`/api/v1/network/overview`）通过 `nas_network::run_json` 调用
  `/usr/bin/ip -j address show`（以及路由/DNS 等只读查询），这些查询走 netlink socket，
  因此 `nasd.service` 的 `RestrictAddressFamilies` **必须**包含 `AF_NETLINK`。
- 该值统一为 `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`，与
  `nas-privd.service`（`AF_UNIX AF_NETLINK`）在「允许 netlink」这一点上保持一致。
- **只放行这一个地址族**，不因此放宽任何其他沙箱限制：`PrivateDevices`、`ProtectHome`、
  `ProtectSystem`、`ProtectKernel*`、`NoNewPrivileges`、空 `CapabilityBoundingSet` 全部保持原样。
- 仓库模板 `deploy/systemd/nasd.service` 与现网 `/etc/systemd/system/nasd.service` 必须同步，
  避免下次部署把缺陷带回来。

**背景（2026-12-08 实测）：** 现网 unit 原为 `AF_UNIX AF_INET AF_INET6`，缺少 `AF_NETLINK`。
后果是 `ip` 命令在沙箱内报 `Cannot open netlink socket: Address family not supported by protocol`，
`nasd` 记录 `无法读取网络信息`，`/api/v1/network/overview` 返回 **503**，前端网络页无数据。
复现方式（不重启服务）：

```bash
sudo systemd-run --uid=nasd \
  --property=RestrictAddressFamilies="AF_UNIX AF_INET AF_INET6" \
  --wait --pipe /usr/bin/ip -j address show
# -> Cannot open netlink socket: Address family not supported by protocol
```

补上 `AF_NETLINK` 后同一条命令返回完整 JSON。

**安全影响：** netlink 只用于**只读**的地址、路由、链路与 DNS 查询，不产生任何写操作；
`nasd` 仍是空 capability、非 root，`CAP_NET_ADMIN` 不在其 capability 集合中，
因此即使可以打开 netlink socket 也无法修改网络。网络写路径继续由 `nas-privd` 承载。

## 修改决策的流程

如果确实需要修改上述决定：

1.  说明原决定和修改原因。
2.  说明对代码、数据、部署和维护的影响。
3.  提供迁移路径和回滚方案。
4.  等待用户确认。
5.  更新本文件及相关产品/架构/技术文档。

不得仅因为某个依赖或 Agent 更偏好另一种技术，就自行改变已确认的决策。
