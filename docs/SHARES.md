# M6 用户、权限与共享：设计与安全边界

M6 尚未实现：本文先固定身份模型、特权接口与安全边界，待 samba 安装后按此实现与验收。
安装需要用户在 NAS 上执行 `sudo pacman -S --needed samba`（Agent 无免密 sudo）。

## 1. 目标与顺序

1. Linux 系统用户与组管理（创建/禁用/删除、组归属）。
2. Samba 用户映射与 SMB 密码（`smbpasswd`/`pdbedit`），与 Web 会话用户分离。
3. 共享 CRUD（路径、只读、允许用户/组、创建掩码），服务状态与日志。
4. POSIX 权限展示，ACL 展示/管理（`getfacl`/`setfacl`）。
5. NFS 在 SMB 稳定后另行设计。

## 2. 身份模型

- `users` 表中的 Web 账号只用于面板登录（Argon2id），**不是** Linux 用户，也不直接决定 SMB 权限。
- 新增 `linux_users` 视图/映射：Web 账号可绑定一个 Linux 用户名（`users.linux_user`），共享访问以 Linux 用户身份生效。
- SMB 密码独立于 Web 密码：只经特权助手调用 `smbpasswd -s`，密码通过 stdin 写入，不进入命令行、审计或日志。
- 禁止创建/修改保留名：`root`、`nobody`、`nasd`、`nas-privd` 及系统 UID < 1000 的账号；用户名限 `[a-z_][a-z0-9_-]{0,31}`。

## 3. 特权 RPC 草案（nas-protocol::privd）

| RPC | 参数 | 约束 |
| --- | --- | --- |
| `LinuxUsers` | 无 | 只读，返回用户/组/UID/禁用状态 |
| `CreateLinuxUser` | `name`, `groups` | 固定 `/usr/bin/useradd -m -U -s /usr/bin/nologin`；组必须已存在且在白名单内 |
| `LockLinuxUser` / `UnlockLinuxUser` | `name` | `usermod -L/-U`；禁止锁定当前绑定管理员 |
| `DeleteLinuxUser` | `name` | 先确认无共享正在使用；不删除家目录，除非显式 `purge_home` 且二次确认 |
| `SetSambaPassword` | `name` | 密码走 stdin；`smbpasswd -s`；不写审计明文 |
| `SambaUsers` | 无 | `pdbedit -L` 只读 |
| `WriteShares` | `shares: Vec<ShareSpec>` | 由 privd 渲染固定模板、`testparm` 校验、备份后原子替换、失败回滚 |
| `SambaStatus` | 无 | `systemctl show smb.service` 只读 |

`ShareSpec`：`name`（`[A-Za-z0-9._-]{1,32}`，不得为 `global`/`homes`/`printers`）、
`path`（必须位于允许根 `/data/files` 或 `/data/shares` 之下）、`read_only`、`valid_users`、
`valid_groups`、`create_mask`、`browseable`。

配置写入流程：读取现状 → 生成候选 `rust-nas.conf` → 备份原文件 → `testparm -s` 校验 →
原子重命名 → `smbcontrol smbd reload-config`；任一步失败保留旧配置并返回原因。

## 4. API 草案

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/api/v1/linux-users` | 管理员只读列表 |
| `POST` | `/api/v1/linux-users` | 创建用户（二次确认用户名） |
| `DELETE` | `/api/v1/linux-users/{name}` | 删除/锁定（二次确认） |
| `POST` | `/api/v1/linux-users/{name}/smb-password` | 设置 SMB 密码 |
| `GET` | `/api/v1/shares` | 共享与服务状态 |
| `POST` | `/api/v1/shares` | 新建共享 |
| `PATCH` | `/api/v1/shares/{name}` | 修改共享 |
| `DELETE` | `/api/v1/shares/{name}` | 删除共享（不动数据目录） |

所有写操作仅管理员可用，写审计：`share.create`、`share.update`、`share.delete`、
`linux_user.create`、`linux_user.lock`、`linux_user.delete`、`samba.password`（不含明文）。

## 5. 安全边界

- 共享路径必须经 `nas-files::Root` 规范化与符号链接检查，禁止 `..`、绝对路径绕出允许根。
- 删除共享只删除配置，不删除目录内容；目录清理需要单独的破坏性流程。
- 配置校验失败、reload 失败都不得留下半写入的 `rust-nas.conf`。
- SMB 密码、Web 密码、会话令牌都不进入审计与 journald 参数。
- 未启用 Samba 时共享接口返回 503，不展示“可创建”的假状态。

## 6. 验收标准

1. 创建共享后 `testparm` 通过，`smbclient` 以授权用户读写成功，未授权用户被拒绝。
2. 破坏候选配置时 `testparm` 拒绝、旧配置保留、服务不中断。
3. 删除共享后目录内容仍在，审计完整。
4. 普通用户与只读用户不能调用任何用户/共享写接口。
5. 服务状态与 `systemctl`、Samba 日志一致。

## 7. 待决事项

- Web 用户是否允许自助修改自己的 SMB 密码。
- ACL 管理是否开放给普通目录，还是仅共享根目录。
- NFS 的启用条件与顺序。

## 8. 实施分步清单

前置：用户在 NAS 执行 `sudo pacman -S --needed samba` 并确认版本（`pacman -Q samba`）；
是否 `systemctl enable --now smb nmb` 需要单独授权。以下步骤按顺序实现，每步独立提交与验收。

### 步骤 1：领域模型与校验（无特权）

- 新增 `crates/nas-shares`：`ShareSpec`、共享名校验、允许根校验（`/data/files`、`/data/shares`）、
  `rust-nas.conf` 模板渲染、`testparm` 输出解析。
- 新增 `crates/nas-users`：Linux 用户名/组名校验、保留名单（`root`、`nobody`、`nasd`、`nas-privd`）、
  UID 范围策略。
- 验收：`cargo test -p nas-shares -p nas-users`；恶意名称、`..`、绝对路径、`[global]` 覆盖均被拒绝；
  模板输出有 golden 测试。

### 步骤 2：协议层

- `crates/nas-protocol/src/privd.rs`：新增 `LinuxUsers`、`CreateLinuxUser`、`LockLinuxUser`、
  `UnlockLinuxUser`、`DeleteLinuxUser`、`SetSambaPassword`、`SambaUsers`、`WriteShares`、`SambaStatus`
  及对应错误码；`ShareSpec` 放在协议层供前端复用。
- `crates/nas-protocol/src/lib.rs`：`LINUX_USERS_PATH`、`SHARES_PATH`、请求/响应 DTO。
- 验收：native 与 wasm32 编译；序列化 round-trip；不引入系统调用。

### 步骤 3：特权助手实现

- `crates/nas-privd/src/main.rs`：固定路径 `/usr/bin/{useradd,usermod,userdel,smbpasswd,pdbedit,testparm,smbcontrol,systemctl}`；
  密码只经 stdin；超时 10 秒；输出上限 4096 字节；审计 `action=linux_user.*|samba.password|share.write`。
- 配置写入：读取现状 → 渲染候选 → 备份 `/etc/samba/rust-nas.conf` → 临时文件 → `testparm -s` 校验 →
  原子重命名 → `smbcontrol all reload-config`；任一步失败恢复旧文件且不 reload。
- 验收：参数校验与错误路径单测；非 root 环境验证拒绝；root 路径由部署验收覆盖。

### 步骤 4：API 与审计

- `crates/nas-api/src/shares.rs`、`users.rs` 扩展：RBAC（仅管理员写）、二次确认、审计
  `share.create/update/delete`、`linux_user.create/lock/delete`、`samba.password`（不含明文）。
- Samba 未安装或服务不可用时共享接口返回 503，不展示假状态。
- 验收：401/403/422/409/503 测试；审计记录可查询；OpenAPI 同步。

### 步骤 5：界面

- 新增共享页与 Linux 用户管理区，沿用 `row_button` + `RowActionKind`、两段式确认与错误提示。
- 验收：无头 Chrome 渲染与只读交互；写操作人工点一次确认。

### 步骤 6：安装与配置

- `deploy/install.sh`：创建 `/etc/samba/rust-nas.conf`（初始为空模板）、在 `smb.conf` 末尾追加
  `include = /etc/samba/rust-nas.conf`（先备份原文件，已存在则不重复追加）；创建 `/data/shares`。
- unit：`nasd.service` 增加 `After=smb.service`（`Wants` 可选），Samba 故障不阻塞面板启动。
- 文档：部署与回滚步骤写入 `docs/DEPLOYMENT.md`。

### 步骤 7：端到端验收矩阵

1. 创建 Linux 用户 → 设置 SMB 密码 → `pdbedit -L` 可见。
2. 创建共享 → `testparm` 通过 → reload → `smbclient` 授权读写成功、未授权拒绝。
3. 删除共享后目录内容仍在；审计完整。
4. 故意写入非法配置：`testparm` 拒绝、旧配置保留、服务不中断。
5. 服务重启后面板状态与 `systemctl` 一致。
6. 普通用户/只读用户不能调用任何写接口。

### 依赖与风险

- 步骤 1、2、4、5 不需要 root，可先实现与单测；步骤 3、6、7 需要 samba 与 root。
- 任何一步都不允许把 SMB 密码写入命令行、审计、日志或 Git。
- `smb.conf` 修改前必须备份；配置校验失败必须回滚，不接受“先写入再修复”。

## 9. 实现与实测结果（2026-12-08）

Samba 4.25.1 已安装并启用；`smb.service` 监听 `lo` 与已核对的 LAN 接口 `enp1s0`。受控配置 `/etc/samba/rust-nas.conf` 由 `/etc/samba/smb.conf` 的固定 include 引入。

已实测通过（`/home/Agonie/acceptance/m6-final-20261208/`，最终一轮 `run-20261208130748-b887a0`：PASS 115 / FAIL 0 / SKIP 1 / INFO 3，其中 SKIP 为“日志级别不记录连接明细”的信息项、INFO 为“删除共享保留目录”等设计确认）：

- 受管账号：仅创建/操作带 `Rust NAS SMB account` 标记、nologin、无家目录的账号；普通 Linux 账号只读展示。
- SMB 密码：`smbpasswd` 密码只经 stdin；`pdbedit -L` 可见账号；锁定通过 `smbpasswd -d` 同步禁用 SMB 登录，解锁恢复。
- 共享组：`nas-smb-*` 组创建、成员加入与删除；配置以 `valid users = user, +group` 渲染。
- 共享配置：候选配置在完整 `smb.conf` 下通过 `testparm` 后才原子替换；`smbcontrol smbd reload-config` 生效；删除共享只移除配置，目录保留。
- 权限：共享根必须由 root 拥有、其他用户不可写、祖先目录不可被组/其他用户改名；ACL 非递归，`user:m6test:rwx` 授权后 SMB 写入成功，移除后写入失败。
- 真实 SMB：授权用户上传/下载内容一致；未授权有效账号返回 ACCESS_DENIED；只读共享拒绝写入。
- API：确认头 `X-NAS-Confirm`、`If-Match` 版本校验、待确认变更重试、管理员 RBAC、失败审计均通过。
- 界面：共享编辑、权限面板、共享组管理已接入；浏览器渲染与本地校验见 M6 UI 记录。

未覆盖/限制：

1. 未在浏览器中自动化点击写操作（创建/编辑/删除/ACL/密码），需人工确认一次。
2. `testparm` 拒绝路径未在线上故意制造：API 校验会先拒绝非法配置；回滚代码路径已实现但未触发真实失败。
3. privd 常驻单元仍沿用 M3 的窄权限；新增的 `ReadWritePaths`/能力与短生命周期账号单元仅在部署清单中，未应用到正式服务。
4. 账号组归属（PUT `/linux-users/{name}/groups`）目前只有 API 与验收脚本使用，界面未提供编辑入口。
5. SMB 密码轮转后旧会话可能短暂保持，取决于 Samba 会话表。
6. 最终收尾明确了三处 API 语义（见 `docs/DECISIONS.md` D021）：创建同名账号/组返回
   `409`，删除不存在的共享返回 `404`，ACL 权限接受 `r-x` 写法。验收脚本同时修正了
   “与首次基线比较共享配置”的取样时机，以及随机账号名必须以字母开头（Linux 账号规则）。
