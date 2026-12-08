# M4–M8 部署与回滚清单（待授权执行）

范围：把正式服务从当前构建升级到包含 M8 全部网络中心、M9 与 macOS UI/动效的版本（M7 已取消）。
部署前必须按《部署状态》核对实机二进制/wasm/OpenAPI/`_sqlx_migrations`，不要沿用口头版本。
本清单只描述步骤，**未执行**；所有 root 操作需要用户明确授权。

## 1. 前置检查

- [ ] 用户批准本次部署与维护窗口。
- [ ] M6 已在 NAS 实测（Samba 4.25.1、migration `0006_shares.sql`、受管账号与 ACL）；部署时必须执行迁移并安装 samba。
- [ ] 记录当前版本：`systemctl show nasd.service -p ActiveState -p ExecStart`、
      `sha256sum /usr/lib/rust-nas/nasd /usr/lib/rust-nas/nas-privd`、前端 wasm 文件名与
      `curl /api/v1/openapi.json` 的路径列表；基线应包含 `/network/overview`，不含 `/network/networkd`。
      若与本文 §12「2026-12-08 19:20 实测」记录不一致，先停止并报告差异。
- [ ] 确认工作区干净且 `origin/main` 等于批准部署的提交：`git status --porcelain`、`git log --oneline -1`。
- [ ] 重新构建并记录摘要（不要在部署时使用来历不明的二进制）：
      `mise run check && mise run release`，保存 `sha256sum target/release/nasd target/release/nas-privd`
      与 `crates/nas-web/dist` 的 wasm 文件名。
- [ ] 确认 `migrations/` 为 `0001`–`0006`；M6 新增 `0006_shares.sql`，其余里程碑未新增 migration。
      本项目用 sqlx 管理迁移，**不写 `PRAGMA user_version`**；迁移状态以 `_sqlx_migrations` 记录数 +
      `shares` 等目标表是否存在为准。
- [ ] 确认 `/data` 剩余空间足够存放备份（二进制约 13 MB、前端约 17 MB、数据库按实际大小）。
- [ ] 确认 `/data/nas` 不存在或为空（首次部署会创建，属主 `nasd:nasd`，权限 `0750`）。
- [ ] 确认 `/data/mnt` 不存在（首次部署会创建，权限 `0755`）。
- [ ] 确认已安装 samba（`pacman -Q samba`），`smb.service` 可用；安装脚本会校验 `smb.conf` 是否包含受控 include。
- [ ] 记录当前监听与连接：`ss -ltnp | grep 8080`、`systemctl status nasd nas-privd`。
- [ ] 注意监听地址的来源，**有三个地方会写 `NASD_LISTEN`，优先级从低到高**：

      | 位置 | 仓库模板值 | 说明 |
      | --- | --- | --- |
      | `deploy/systemd/nasd.service` 的 `Environment=` | `0.0.0.0:8080` | 仓库模板 |
      | 现网 `/etc/systemd/system/nasd.service` 的 `Environment=` | `127.0.0.1:8080` | **可能被手工改成仅回环** |
      | `/etc/rust-nas/nasd.env` | `0.0.0.0:8080` | `EnvironmentFile=` 最后加载，**覆盖前两者** |

      **`systemctl show nasd -p Environment` 只显示 unit 内联值，不包含 env 文件的内容**，
      因此它可能显示 `127.0.0.1:8080` 而实际监听的是 `0.0.0.0:8080`。
      **判断实际监听必须以 `ss -ltnp | grep 8080` 为准**，或直接访问 `http://<LAN-IP>:8080` 验证。
      局域网访问依赖 `0.0.0.0:8080`（或明确的 LAN 地址）。

## 2. 备份（root）

```bash
stamp=$(date +%Y%m%d-%H%M%S)
commit=$(git -C /home/Agonie/rust-nas rev-parse --short HEAD)
backup=/var/backups/rust-nas/${stamp}-${commit}
install -d -m 0700 "$backup"
cp -a /usr/lib/rust-nas/nasd /usr/lib/rust-nas/nas-privd "$backup/"
cp -a /usr/share/rust-nas/web "$backup/web"
cp -a /etc/systemd/system/nasd.service /etc/systemd/system/nas-privd.service "$backup/"
cp -a /etc/rust-nas "$backup/etc-rust-nas"
sqlite3 /var/lib/rust-nas/nasd.sqlite3 ".backup '$backup/nasd.sqlite3'"
sha256sum /usr/lib/rust-nas/nasd /usr/lib/rust-nas/nas-privd "$backup"/nasd "$backup"/nas-privd
systemctl status nasd nas-privd --no-pager > "$backup/status-before.txt"
```

- [ ] 备份目录权限 `0700`，记录路径。
- [ ] 数据库使用 `.backup` 在线备份，不要直接复制正在写入的 WAL 文件。

## 3. 安装（root，不启动）

```bash
cd /home/Agonie/rust-nas
sudo deploy/install.sh
```

脚本行为：安装 `nasd`/`nas-privd` 到 `/usr/lib/rust-nas`，覆盖 `/usr/share/rust-nas/web`，
安装两个 unit，创建 `nasd` 用户与 `/data/nas`（数据根）、`/data/mnt`（挂载根），已存在的 `/etc/rust-nas/*.env` 不会被覆盖；
若存在 samba，则校验 `smb.conf` 含受控 include，缺失时按模板创建（不覆盖已有配置）；
最后执行 `systemd-analyze verify` 与 `daemon-reload`，**不启动服务**。

- [ ] 核对 `systemctl cat nas-privd` 含
      `CapabilityBoundingSet=CAP_CHOWN CAP_SYS_ADMIN CAP_SYS_RAWIO CAP_DAC_OVERRIDE CAP_FOWNER CAP_NET_ADMIN`、
      `RestrictAddressFamilies=AF_UNIX AF_NETLINK`、`PrivateDevices=no`、
      `ReadWritePaths` 含 `/data/mnt /etc/systemd/network` 与 `-/var/lib/rust-nas/network-backup`
      `-/var/lib/rust-nas/network-transactions`。
- [ ] 核对 `/etc/rust-nas/nasd.env` 的 `NASD_LISTEN`（局域网访问应为 `0.0.0.0:8080`）、`NASD_DB_PATH`、`NASD_WEB_DIST`、
      `NASD_PRIVD_SOCKET`、`NASD_FILES_ROOT=/data/nas`；该文件为 `0640 root:nasd`，需 root 查看。
      `NASD_FILES_ROOT` 缺失会导致文件接口 503，`deploy/config/nasd.env.example` 已提供默认值。
      确认 unit 模板包含 `EnvironmentFile=-/etc/rust-nas/nasd.env`，否则 env 文件不会生效。
- [ ] 核对 `/etc/rust-nas/privd.env` 的 `NAS_PRIVD_ALLOWED_UID` 等于 `id -u nasd`。
- [ ] 核对 `/data/nas` 属主与权限（`nasd:nasd 0750`）、`/data/mnt` 权限（`root:root 0755`）。
- [ ] 核对 `/etc/samba/rust-nas.conf` 存在且 `testparm -s` 通过；`smb.service` 运行中。

## 4. 启动与验证

```bash
sudo systemctl restart nas-privd
sudo systemctl restart nasd
systemctl status nas-privd nasd --no-pager
journalctl -u nas-privd -u nasd -n 50 --no-pager
```

- [ ] `curl -sS http://127.0.0.1:8080/api/v1/health` 返回 200 与版本号。
- [ ] 匿名 `GET /api/v1/storage/disks`、`/api/v1/files` 返回 401。
- [ ] 登录后 `GET /api/v1/storage/disks` 中 `sda`/`sdb` 的型号、序列号、容量、UUID、挂载点正确。
- [ ] `GET /api/v1/storage/disks/sda/smart` 返回真实 `passed` 与温度（此时 privd 为 root，
      不再出现 Permission denied）。
- [ ] `GET /api/v1/files?path=` 返回共享根目录内容；管理员可创建并删除一个测试目录。
- [ ] `GET /api/v1/shares` 返回 `samba.installed=true`；创建测试共享后 `testparm` 通过、`smbclient` 授权读写成功。
- [ ] 局域网浏览器：登录、存储页渲染、SMART 查询、文件页浏览与上传/下载各一次。
- [ ] 网络页：网卡/地址/路由/DNS/连接计数、networkd 列表、防火墙摘要、三个网络服务状态渲染正常。
- [ ] `systemctl show nasd -p RestrictAddressFamilies` 必须包含 `AF_NETLINK`
      （期望 `AF_INET AF_INET6 AF_NETLINK AF_UNIX`）。**缺这一项网络页一定 503**：
      `ip -j address show` 走 netlink，被沙箱拒绝后 `/api/v1/network/overview` 直接返回 503，
      日志出现 `无法读取网络信息` / `ip 命令返回失败`。
- [ ] 匿名 `GET /api/v1/network/overview` 返回 **401**（不是 503）；登录后返回 200 且含真实网卡。
- [ ] 正式环境网络写路径必须关闭：`POST /api/v1/network/networkd/preview` 与
      `/apply` 返回 **404**（`NASD_NETWORK_WRITE` 未开启）；写路径只在 `ip netns` 验收。
- [ ] 若确需演练，显式设 `NASD_NETWORK_WRITE=1` 并在维护窗口内完成；结束后恢复 0 并复核 404。
- [ ] 审计页“运行日志”能读取 `nasd.service` 与 `nas-privd.service` 的最近 200 行。
- [ ] 主题切换（跟随系统/浅色/深色）与通知中心可用；刷新后主题偏好保留。
- [ ] 审计页能看到本次部署后的登录与文件操作记录。
- [ ] 记录部署时间、提交、两个二进制与 wasm 的 sha256。

## 5. 回滚（root）

触发回滚后执行，顺序与部署相反：

```bash
sudo systemctl stop nasd nas-privd
sudo install -m 0755 "$backup/nasd" "$backup/nas-privd" /usr/lib/rust-nas/
sudo rm -rf /usr/share/rust-nas/web && sudo cp -a "$backup/web" /usr/share/rust-nas/web
sudo cp -a "$backup"/nasd.service "$backup"/nas-privd.service /etc/systemd/system/
sudo cp -a "$backup/etc-rust-nas/." /etc/rust-nas/
sudo systemctl daemon-reload
sudo systemctl start nas-privd nasd
```

- [ ] 数据库默认**不恢复**：旧版 `nasd` 会忽略新增的 `shares` 表，保留升级后的数据库可避免丢失会话与审计。
      只有在数据库损坏时才恢复 `$backup/nasd.sqlite3`，并明确告知会丢失升级后的会话与审计。
- [ ] `/data/nas` 与 `/data/mnt` 保留：前者是用户数据，后者是挂载根目录。
      仅当 `/data/mnt` 下没有挂载时才可删除。
- [ ] 回滚后核对 `/usr/lib/rust-nas` 摘要等于备份记录，wasm 文件名回到备份中的版本（当前线上基线为 `nas-web-c0c67dd1d703aa2d_bg.wasm`，
      以 `curl -s http://<host>:8080/ | sha256sum` 与备份 `web/index.html` 的摘要为准）。
- [ ] `curl /api/v1/health` 200，登录与概览页正常。

## 6. 回滚触发条件

- `nasd` 或 `nas-privd` 启动失败、反复重启，或 `daemon-reload` 后 unit 校验失败。
- `/api/v1/health` 持续 5xx 超过 2 分钟。
- 登录不可用、页面白屏，或静态资源 404。
- 存储/文件接口持续 5xx，且日志指向新版本缺陷。
- 权限异常（例如文件接口能读到共享根目录之外的内容）——立即回滚并保留现场。

## 7. 风险与注意事项

- `nas-privd` 权限扩大：新增 `CAP_SYS_ADMIN`、`CAP_SYS_RAWIO`，关闭 `PrivateDevices`。
  这是 SMART 与受控挂载的前提，但属于安全面变更；回滚时随 unit 一并恢复。
- SMART 依赖 privd：privd 不可用时 SMART 返回 503，其余功能不受影响。
- `/data/mnt` 只是挂载根，不写入 `/etc/fstab`，重启后受控挂载不会自动恢复。
- 首次验证“挂载成功”需要一块未挂载的设备；禁止用 `/`、`/boot`、`/data` 所在磁盘试验。
  建议使用 U 盘或临时空分区，并在确认页核对设备名与序列号。
- M4 工具栏按钮（新建目录/重命名/上传/删除）与 M5 挂载二次确认在自动化中存在点击缺口，
  部署后需人工各点一次并记录结果。

## 8. 网络变更演练（M8 部署后必做，需维护窗口）

M8 的候选应用只在 `ip netns` 中验收过，正式 networkd 上尚未演练。部署后按下述顺序做一次低风险验证：

1. 保持 SSH 会话与浏览器两个入口；记录 `ip -j address show`、`ip -j route show default` 与
   `/etc/systemd/network` 当前内容。
2. 确认目标接口**不是** `enp1s0`、不是默认路由接口、不是 `lo`。本机目前只有 `enp1s0` 与 `lo`，
   两者都被硬保护，因此没有可安全演练的接口。若确有第二块网卡或测试用 dummy/网桥，再继续；
   否则跳过实际应用，只验证预览拒绝路径。
3. 有第二块网卡时：生成候选 → 预览确认无 `blocked_reason` → 应用 → 在 120 秒内确认；
   超时场景必须留下“已自动回滚”的审计记录。失败时立即通过 SSH 恢复备份目录中的旧文件并
   `networkctl reload && networkctl reconfigure <接口>`。
4. 禁止在正式机上测试防火墙写操作（未实现）；nftables 只读。

## 9. 升级（已有安装）

- [ ] 按 §2 备份二进制、unit、配置、数据库与前端。
- [ ] `git -C /home/Agonie/rust-nas fetch && git checkout <批准提交>`，重新 `mise run check && mise run release`。
- [ ] 停止服务：`sudo systemctl stop nasd nas-privd`。
- [ ] 运行 `sudo deploy/install.sh`（不覆盖 `/etc/rust-nas/*.env`，安装新 unit 与前端）。
- [ ] 启动并执行 §4 验证；数据库 migration 只前进不后退。
- [ ] 失败时按 §5 回滚二进制与前端；数据库默认保留（旧版会忽略新表）。

## 10. 卸载

仅在用户明确要求时执行；卸载不会删除用户数据。

```bash
sudo systemctl disable --now nasd nas-privd
sudo systemctl daemon-reload
sudo rm -f /etc/systemd/system/nasd.service /etc/systemd/system/nas-privd.service
sudo rm -rf /usr/lib/rust-nas /usr/share/rust-nas
# 配置与状态默认保留，确认不再需要后再手动删除：
# /etc/rust-nas /var/lib/rust-nas /var/backups/rust-nas
# /data/nas /data/mnt 属于用户数据，禁止自动删除
```

- [ ] 卸载前备份数据库与审计；记录卸载原因。
- [ ] 保留 `/data/nas`、`/data/mnt` 与 Samba 配置，除非用户明确要求清理。
- [ ] 若创建过网络事务，检查 `/var/lib/rust-nas/network-transactions` 中没有 `pending` 事务，
      有则先确认或回滚，再停止服务。

## 11. 常见故障恢复

- **nasd 启动失败**：`journalctl -u nasd -n 100`；确认 `NASD_DB_PATH` 可写、migration 未失败、前端目录含 `index.html`。
  数据库损坏时先停服务，用最近备份恢复；不要在生产库上运行 `sqlite3 .recover` 之外的重建操作。
- **nas-privd 未就绪**：`systemctl status nas-privd`；确认 `/run/rust-nas` 权限与 `NAS_PRIVD_ALLOWED_UID`。
  特权助手不可用时只影响 SMART/挂载/共享/网络/日志读取，不影响登录与只读概览。
- **网络事务卡在 pending**：查看 `/var/lib/rust-nas/network-transactions/*.json`；管理员在页面点“立即回滚”，
  或等待 120 秒自动回滚。若定时器未运行，手动执行
  `sudo /usr/lib/rust-nas/nas-privd net-rollback <事务ID>`，再核对接口地址。
- **管理页面白屏**：先看浏览器控制台与 `nasd` 静态资源日志；回滚前端目录到备份版本即可，数据库不需要回滚。
- **磁盘写满**：审计与任务表可能增长；确认 `/var/lib/rust-nas` 与日志占用，按保留策略清理审计，不要删除用户数据。
- **登录被限速**：等待限速窗口结束或从可信网络登录；不要通过重启服务绕过限速。

## 12. 部署后记录

### 2026-12-08 14:36 首次部署 M6（`72646c9`，M6 + M8 只读块）

- 提交：`72646c9`（`5883dee` 的文档提交；代码等价）。
- 备份：`/var/backups/rust-nas/20261208-143526-m6-deploy`。
- `nasd` sha256：`8dab6035bc666be4bc84c535e8aa88c6d463fe15fbf5b31d8921e32a1836d25d`。
- `nas-privd` sha256：`1617cffdfaef616af368552b441c864c7ef221a6c973a9a23c7ec88b77a6aaed`。
- 前端：`nas-web-983f0cf64cf59005_bg.wasm`（当时构建）。
- 迁移：`_sqlx_migrations` 由 5 条增至 **6 条**（新增 `6:shares`），`shares` 表已建。
- 核验：`/api/v1/shares`、`/api/v1/linux-users` 已上线且匿名 401；`smb.service` active；
  `testparm` 通过；服务 14:40 启动。
- 回滚：无（未触发）。

### 2026-12-08 16:15 当前实机复核（待部署方确认目标版本）

- 实测 `nasd` `ef32303a…`、`nas-privd` `7bf192e3…`、前端 `nas-web-ba157f80…`、OpenAPI 56 条路由；
  `_sqlx_migrations` 6 条、`shares` 表存在、health 200。
- 该构建包含 M8 全部/M9/macOS UI/动效，并包含网络写路由（匿名 401，管理员 + 二次确认 + 审计 + 回滚）。
- 若正式环境要求永久只读，需部署带 `NASD_NETWORK_WRITE=0`（release 默认关闭）的构建并确认写路由 404；
  在完成前不得声称写路径不存在。

### 2026-12-08 18:29 部署 `f68ad86`（第二批动效 + 移动端字段切换修复）

- 提交：`f68ad86`（只改动前端：`index.html` / `app.rs` / `dashboard.rs` / `motion.rs` / `platform/mod.rs`）。
- 备份：`/var/backups/rust-nas/20261208-182957-f68ad86`（含部署前的 `web/`、二进制、unit 与 `nasd.sqlite3`）。
- 前端：index.html sha256 `352dd1106962a4b05f5f996689038368c276579efdf1f6d5372c390f691c7baf`；
  wasm `nas-web-c0c67dd1d703aa2d_bg.wasm`（18:29 落地 `/usr/share/rust-nas/web/`）。
- 迁移：`_sqlx_migrations` **6 条**；备份 `migrations-before.txt` 记录为 6，本次未新增迁移。
- `nasd` sha256：`ecf7edfb934f3dccbf3d766fe0c97da026081b3184b1551ae3eb435d63420c42`。
- `nas-privd` sha256：`7bf192e3b0d0e236c43d85d1f1967c22a816b2e7d3c85f5ae758742bafe508d0`。
- 核验：服务 18:30 启动，active + enabled；8080 下发 index.html 与 wasm 同上；无回滚。
- 注：该次备份 `web/` 内的 `nas-web-214762a40c0cf3a2_bg.wasm` 是**部署前**版本，
  不要据此判断线上当前构建；判断线上版本请用 `curl -s http://<host>:8080/ | sha256sum`
  与干净 worktree 构建的 `dist/index.html` 比对，不要只看 wasm 文件名。

### 2026-12-08 19:01 补 `AF_NETLINK` 修复网络页 503

- 提交：`539da60`（unit 模板 + D026 + 部署清单 + 安全审查）。
- 备份：`/var/backups/rust-nas/20261208-190145-af-netlink`（改动前的 `nasd.service`）。
- 变更：仅 `/etc/systemd/system/nasd.service` 的
  `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6` → `AF_UNIX AF_INET AF_INET6 AF_NETLINK`，随后重启 `nasd`。
  **二进制、前端与数据库均未改动**（`nasd` sha256 仍为 `ecf7edfb…`）。
- 核验：匿名 `GET /api/v1/network/overview` 由 **503** 变为 **401**；登录后返回 200 且含真实网卡数据。
  `systemctl show nasd -p RestrictAddressFamilies` = `AF_INET AF_INET6 AF_NETLINK AF_UNIX`。
- 回滚：无（未触发）。回滚方法见 D026 与 §11：恢复备份中的 `nasd.service` 后 `systemctl daemon-reload && systemctl restart nasd`。

### 记录模板（下次部署）

- [ ] 时间、提交、备份路径、二进制与 wasm sha256、`_sqlx_migrations` 记录数与目标表、验证结果、回滚状态。
- [ ] 核对 `NASD_FILES_ROOT=/data/nas`（属主 `nasd:nasd 0750`），文件接口不再返回 503。
- [ ] 更新 `docs/ROADMAP.md` 部署说明与 `docs/DECISIONS.md`（若部署方式有变化）。
