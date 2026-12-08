# M8 网络中心：设计与安全边界

M8 按「先只读、再候选配置、最后受控变更」推进；任何网络写操作在实现前必须满足本文的回滚约束。

## 1. 范围与顺序

1. 只读展示：网卡、地址、路由、DNS、networkd 配置、nftables 状态、已安装网络服务状态。
2. networkd 候选配置生成与校验（只预览，不应用）。
3. 受控应用 + 自动回滚（先在 network namespace 验收）。
4. nftables 受控管理（在第一阶段只读稳定后再设计写操作）。
5. DAE、Mihomo、Magpie 等已安装服务的状态管理（复用 systemd 只读接口）。

## 2. 只读数据来源

| 数据 | 来源 | 说明 |
| --- | --- | --- |
| 网卡、MAC、MTU、operstate、carrier、speed、duplex、type | `/sys/class/net/<name>` | 不依赖外部命令；跳过 `lo` 的吞吐统计但保留展示 |
| IPv4/IPv6 地址、前缀、scope、flags | `/usr/bin/ip -j address show` | iproute2 是系统基础组件；固定路径与参数、超时 5 秒、输出上限 256 KiB |
| 路由（含默认路由、多表） | `/usr/bin/ip -j route show table all`、`/usr/bin/ip -j -6 route show table all` | 只读；按表分组展示 |
| DNS | `/etc/resolv.conf`、`/run/systemd/resolve/resolv.conf`，可选 `resolvectl status --json=short` | 不修改；解析失败时展示原始文件 |
| networkd 配置 | `/etc/systemd/network`、`/run/systemd/network` | 只读列出文件名、类型、大小与内容摘要；符号链接不跟随 |
| nftables | `nas-privd` 执行 `/usr/bin/nft -j list ruleset` | 需要 CAP_NET_ADMIN，走特权助手只读 RPC；输出裁剪 |
| 网络服务 | 现有 `ServiceStatus` RPC | 白名单：`dae.service`、`mihomo.service`、`magpie.service`；未安装显示未安装 |

约束：

- 只读接口不调用任何写命令；`ip`/`nft` 固定路径与参数数组，设置超时、输出上限和退出码检查。
- 输出必须标注采集时间与来源；命令失败时返回明确错误，不用空数组伪装“没有配置”。
- 前端不得推断或伪造链路状态；所有值来自后端。

## 3. API 草案

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/api/v1/network/overview` | 网卡、地址、路由、DNS 汇总 |
| `GET` | `/api/v1/network/networkd` | networkd 配置文件列表与内容 |
| `GET` | `/api/v1/network/firewall` | nftables 规则摘要（管理员） |
| `GET` | `/api/v1/network/services` | DAE/Mihomo/Magpie 等白名单服务状态 |
| `POST` | `/api/v1/network/networkd/preview` | 生成候选配置并校验，不落盘 |
| `POST` | `/api/v1/network/networkd/apply` | 应用候选并启动回滚计时（后续实现） |
| `POST` | `/api/v1/network/networkd/confirm` | 管理员确认连接正常，提交变更（后续实现） |

写接口仅管理员可用，必须带二次确认与审计；预览与应用分离。

## 4. 候选配置与自动回滚（设计）

1. 只允许操作 `/etc/systemd/network` 下匹配 `^[0-9]{2}-[a-z0-9-]+\.(network|link|netdev)$` 的文件；
   符号链接、目录穿越、其他路径一律拒绝。
2. 生成候选前读取原文件并保存到 `/var/lib/rust-nas/network-backup/<事务 ID>/`，记录 sha256。
3. 候选写入临时文件 → `networkctl reload` → 在 10 秒内核对目标接口的地址/路由；
   失败立即恢复备份并再次 reload。
4. 成功后启动 **独立于 nasd 的回滚定时器**（`systemd-run --on-active=120s` 的短生命周期单元），
   若管理员在 Web 点击确认，则写入确认标记并取消定时器；超时未确认则恢复备份并 reload。
   这样即使网络中断导致 nasd 不可达，也能自动恢复。
5. 禁止修改承载当前管理会话或默认路由的接口：通过会话来源 IP 与 `ip route get <ip>` 判定，
   命中时直接拒绝（MVP 的硬保护）。
6. 应用与回滚都写审计：事务 ID、目标文件、接口、候选摘要、结果、确认/超时。
7. 所有写操作先在 `ip netns` 的隔离命名空间验收，不在正式网络配置上试验。

## 5. nftables 与网络服务

- nftables 第一阶段只读：展示表、链、规则数量与关键规则；写操作另行设计（需回滚与防锁死）。
- 网络服务只做状态与日志入口，不修改其配置；服务名白名单固定，未安装时显示“未安装”。

## 6. 验收标准

1. 只读字段与 `ip -j`、`networkctl`、`resolvectl`、`nft -j` 逐项一致。
2. 只读接口不产生任何系统写操作；命令失败返回明确错误。
3. 候选配置校验失败时旧配置完全不变；应用失败自动恢复。
4. 未确认变更在超时后自动回滚，审计可追踪。
5. 默认不开放公网端口，不修改防火墙默认策略。
6. 界面在桌面与窄屏可用，危险操作二次确认。

## 7. 实施分步

**进度（2026-12-08）：** 第 1、2 步已完成——`nas-network` 只读模型、`GET /api/v1/network/overview`、
网络页（网卡/地址/路由/DNS）；与 sysfs、`ip -j`、resolv.conf 逐项核对通过。其余步骤待继续。


1. `nas-network` 只读模型与 `ip -j` 适配 + 单测；API `GET /network/overview`。
2. 网络页只读界面（网卡/地址/路由/DNS）。
3. networkd 配置读取与候选预览（不落盘）。
4. nftables 只读 RPC 与页面区块。
5. 受控应用 + 独立回滚定时器（netns 验收）。
6. 网络服务状态与日志入口。
