# M4/M5/M6 部署与回滚清单（待授权执行）

范围：把正式服务从 M3（`a0573b4`）升级到包含 M4 文件中心、M5 存储中心与 M6 用户/共享的版本。
本清单只描述步骤，**未执行**；所有 root 操作需要用户明确授权。

## 1. 前置检查

- [ ] 用户批准本次部署与维护窗口。
- [ ] M6 已在 NAS 实测（Samba 4.25.1、migration `0006_shares.sql`、受管账号与 ACL）；部署时必须执行迁移并安装 samba。
- [ ] 记录当前版本：`systemctl show nasd.service -p ActiveState -p ExecStart`，确认仍为 `a0573b4`。
- [ ] 确认工作区干净且 `origin/main` 等于批准部署的提交：`git status --porcelain`、`git log --oneline -1`。
- [ ] 重新构建并记录摘要（不要在部署时使用来历不明的二进制）：
      `mise run check && mise run release`，保存 `sha256sum target/release/nasd target/release/nas-privd`
      与 `crates/nas-web/dist` 的 wasm 文件名。
- [ ] 确认 migrations 为 `0001`–`0006`；M6 新增 `shares` 表。
- [ ] 确认 `/data` 剩余空间足够存放备份（二进制约 13 MB、前端约 17 MB、数据库按实际大小）。
- [ ] 确认 `/data/files` 不存在或为空（首次部署会创建，属主 `nasd:nasd`，权限 `0750`）。
- [ ] 确认 `/data/mnt` 不存在（首次部署会创建，权限 `0755`）。
- [ ] 确认已安装 samba（`pacman -Q samba`），`smb.service` 可用；安装脚本会校验 `smb.conf` 是否包含受控 include。
- [ ] 记录当前监听与连接：`ss -ltnp | grep 8080`、`systemctl status nasd nas-privd`。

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
安装两个 unit，创建 `nasd` 用户与 `/data/files`、`/data/mnt`、`/data/shares`，已存在的 `/etc/rust-nas/*.env` 不会被覆盖；
若存在 samba，则校验 `smb.conf` 含受控 include，缺失时按模板创建（不覆盖已有配置）；
最后执行 `systemd-analyze verify` 与 `daemon-reload`，**不启动服务**。

- [ ] 核对 `systemctl cat nas-privd` 含 `CapabilityBoundingSet=CAP_CHOWN CAP_SYS_ADMIN CAP_SYS_RAWIO`、
      `PrivateDevices=no`、`ReadWritePaths=/data/mnt`。
- [ ] 核对 `/etc/rust-nas/nasd.env` 的 `NASD_LISTEN`、`NASD_DB_PATH`、`NASD_WEB_DIST`、
      `NASD_PRIVD_SOCKET`、`NASD_FILES_ROOT=/data/files`；该文件为 `0640 root:nasd`，需 root 查看。
- [ ] 核对 `/etc/rust-nas/privd.env` 的 `NAS_PRIVD_ALLOWED_UID` 等于 `id -u nasd`。
- [ ] 核对 `/data/files` 属主与权限、`/data/mnt` 与 `/data/shares` 权限。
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
- [ ] `/data/files` 与 `/data/mnt` 保留：前者是用户数据，后者是挂载根目录。
      仅当 `/data/mnt` 下没有挂载时才可删除。
- [ ] 回滚后核对 `/usr/lib/rust-nas` 摘要等于备份记录，wasm 文件名回到 `nas-web-9142318dfef76c61`。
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

## 8. 部署后记录

- [ ] 在 `/home/Agonie/acceptance/` 新增本次部署记录：时间、提交、备份路径、二进制与 wasm 摘要、
      验证结果、回滚状态。
- [ ] 更新 `docs/ROADMAP.md` 的部署说明与 `docs/DECISIONS.md`（若部署方式有变化）。
