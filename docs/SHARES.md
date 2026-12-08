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
