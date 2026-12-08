# 存储中心：数据来源、特权边界与高危操作设计

本文记录 M5 存储中心的实现边界与后续高危磁盘操作的安全设计。任务清单见
[ROADMAP](ROADMAP.md)，已确认决策见 [DECISIONS](DECISIONS.md)。

## 1. 只读信息来源

| 数据 | 来源 | 说明 |
| --- | --- | --- |
| 磁盘/分区树、容量、rotational、removable | `/sys/block/<disk>` | 逐项读取，跳过 loop/ram/zram/dm-/md |
| 文件系统类型、UUID | `/run/udev/data/b<major>:<minor>` 的 `ID_FS_TYPE` / `ID_FS_UUID` | `nasd` 运行在 `PrivateDevices=yes` 下，看不到 `/dev/disk/by-uuid`，因此以 udev 数据库为准；`/dev/disk/by-uuid` 仅作兜底 |
| 磁盘完整型号 | udev `ID_MODEL_ENC`（解码 `\xNN` 转义） | sysfs 的 ATA model 会被内核截断，不能用 |
| 挂载点 | `/proc/self/mountinfo` | 只接受源设备以 `/dev/` 开头的条目 |
| 挂载容量/使用率 | `/api/v1/system/metrics`（复用 `nas-metrics` 的 `statvfs`） | 存储页与概览页数值一致 |

约束：

- 只读接口不回退到任何需要 root 的路径；字段缺失时显示“未知/未识别”，不用估算值填充。
- 设备名只允许小写字母与数字（`valid_device_name`），拒绝 `../`、大写、空白和标点。
- udev 数据不可读时 UUID/文件系统为空，接口仍然返回 200 并在界面标明缺失原因。

## 2. SMART 通道

- HTTP：`GET /api/v1/storage/disks/{name}/smart`，需登录。
- 配置了 `NASD_PRIVD_SOCKET` 时，请求经 `nas-privd` 的 `Smart { device }` RPC 执行：
  固定 `/usr/bin/smartctl`、参数数组 `-j -H -i -A /dev/<device>`、10 秒超时并 `kill_on_drop`、输出上限
  由 privd 统一裁剪。未配置特权助手（本地开发）时才由 `nasd` 直接调用同一参数。
- 解析兼容顶层 `messages` 与 `smartctl.messages`：权限不足、USB 桥不识别等情况下返回
  `passed: null` + 原始说明，而不是 500。
- 超出超时返回 503；设备名非法返回 422。

## 3. 受控挂载 / 卸载

### 3.1 策略

- 挂载根固定为 `/data/mnt`，挂载点必须是 `/data/mnt/<name>`：
  `name` 只允许小写字母、数字、`-`、`_`，1–32 字节，不以 `-` 开头。
- 允许的文件系统：`xfs`、`ext4`、`btrfs`、`vfat`、`exfat`；其他类型（含 `tmpfs`）一律拒绝。
- 设备必须是已存在的块设备节点（`/dev/<device>`，且是 block device）。
- 挂载点目录不存在时由 privd 创建；已存在时必须是目录且**为空**，避免遮盖已有数据。
- 目标已挂载或设备已挂载到其他位置时拒绝，不自动“先卸载再挂载”。
- 挂载参数固定为 `-t <fs> -o nosuid,nodev`，不支持用户自定义选项。
- 卸载只允许受控挂载点，不做 `umount -l` 惰性卸载；有进程占用时如实失败。

### 3.2 流程与回滚

1. API 层校验管理员角色、参数、二次确认（`confirm == mount_point`），写入失败审计。
2. privd 复核全部参数后执行固定命令；任何一步失败都返回结构化错误。
3. 挂载返回成功后再次读取 `/proc/self/mounts` 核对；核对失败立即执行回滚卸载。
4. 卸载后同样核对挂载表，仍在表中则报失败。
5. 审计：API 写 `storage.mount` / `storage.unmount`（操作者、挂载点、设备/文件系统或失败原因）；
   privd 在 journald 记录 `action=storage.mount|storage.unmount`、结果与裁剪后的错误输出。

### 3.3 接口

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `POST` | `/api/v1/storage/mounts` | 管理员；body `{device, mount_point, filesystem, confirm}` |
| `DELETE` | `/api/v1/storage/mounts?mount_point=…&confirm=…` | 管理员；成功返回 204 |

错误映射：参数/确认不符 422；设备不存在 422；挂载或卸载失败 409（带原因）；特权助手不可用 503；
非管理员 403。

### 3.4 部署要求

- `nas-privd` 需要 `CapabilityBoundingSet=CAP_CHOWN CAP_SYS_ADMIN CAP_SYS_RAWIO`、
  `PrivateDevices=no`、`ReadWritePaths=/data/mnt`；安装脚本创建 `/data/mnt`。
- `nasd` 保持 `PrivateDevices=yes` 与空 capability，不直接执行 mount/smartctl（除开发回退）。
- 部署与新 unit 生效需要单独授权；未部署前正式服务仍运行 M3 版本。

## 4. 高风险磁盘操作设计（分区 / 格式化，未实现）

M5 只交付设计，不提供任何分区、格式化和清盘入口。后续实现必须满足：

1. **专属 endpoint 与二次确认**：`POST /api/v1/storage/devices/{name}/format` 一类独立接口，
   请求体必须包含 `confirm_device`（设备名）与 `confirm_phrase`（例如“格式化 sdb1”），
   仅管理员可用，且不允许在普通 `PATCH` 中隐式触发。
2. **目标展示**：界面必须同时展示设备名、型号、序列号、容量、当前挂载点与文件系统；
   系统盘（`/`、`/boot`、`/boot/efi` 所在设备及其父磁盘）一律禁止操作。
3. **影响预览**：列出将被删除的分区表/文件系统、将卸载的挂载点、预计丢失的容量与共享引用。
4. **前置检查**：设备未被占用（`findmnt`/`lsof`/`/proc/swaps`）、未加入 mdadm/LVM、未在挂载管理中。
5. **执行顺序**：受控卸载 → `wipefs -a` → `parted`/`sgdisk` 分区 → `mkfs`；
   每一步固定可执行文件与参数数组、超时、输出上限；任一步失败停止并保留现场。
6. **回滚与恢复**：分区表变更前用 `sgdisk --backup` 保存到 root-only 目录，提供恢复命令说明；
   格式化不可回滚，必须在确认页明确写出“不可恢复”，并要求用户手工输入设备名。
7. **审计**：记录操作者、设备、序列号、执行的步骤与结果；失败也要记录。
8. **默认关闭**：能力未完成设计评审前不出现在导航和 API 中。

## 5. 已知限制

- 未接 NVMe 专用字段（如 `nvme smart-log` 的介质错误计数）；当前统一用 smartctl JSON 摘要。
- 未提供设备热插拔自动刷新，需要手动“刷新”。
- 受控挂载不写入 `/etc/fstab`，重启后不会自动恢复；自动挂载需要单独的持久化设计。
