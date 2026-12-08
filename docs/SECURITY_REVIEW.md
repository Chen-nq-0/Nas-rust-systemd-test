# 安全审查（2026-12-08，M9）

范围：`nasd`、`nas-privd`、Web 前端与部署单元。结论按“已验证 / 设计如此 / 已知缺口”分类，
不把未实现的能力写成已完成。

## 1. 身份与会话

- 首次初始化必须由用户创建管理员，无默认密码；密码使用 Argon2id 哈希。
- 会话 Cookie 为 `HttpOnly`、`SameSite`，HTTPS 时设置 `Secure`（当前局域网 HTTP 部署未启用 TLS）。
- 写请求校验 `Origin` 与 `Host` 同源；Cookie 会话的 CSRF 风险由该中间件兜底。
- 登录失败有限速；管理员可撤销单个或全部其他会话；禁用用户会撤销其全部会话。
- RBAC 至少区分管理员、普通用户、只读用户；只读用户不能访问 networkd/防火墙/审计/用户管理等管理员接口。
  **已验证**：API 测试覆盖匿名 401、只读 403、管理员 200。

## 2. 特权边界

- `nasd` 以 `nasd` 用户运行，空 capability，`PrivateDevices=yes`；不直接执行 root 命令。
- `nasd` 的 `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK`。其中 `AF_NETLINK`
  **仅用于只读的地址/路由/链路/DNS 查询**（固定参数 `ip -j address|route show` 等），
  供网络概览接口使用。`nasd` 无 `CAP_NET_ADMIN`，且网络写路径不在 `nasd` 内，
  因此放开该族不构成网络写能力。`nas-privd` 同样含 `AF_NETLINK`，两者口径一致。
- `nas-privd` 以 root 运行，只接受强类型 RPC，没有 `RunShell` 或任意命令字符串入口。
- 外部命令固定可执行文件路径与参数数组，设置超时、输出上限、退出码检查；不拼接 shell。
- 现有特权操作：systemd 服务状态（白名单/普通 unit 只读）、SMART、受控挂载/卸载、Samba 账号与共享、
  文件 ACL、nftables 只读、networkd 受控事务、白名单 journal 读取。
- `nas-privd` capability：`CAP_CHOWN`、`CAP_SYS_ADMIN`、`CAP_SYS_RAWIO`、`CAP_DAC_OVERRIDE`、
  `CAP_FOWNER`、`CAP_NET_ADMIN`；`RestrictAddressFamilies=AF_UNIX AF_NETLINK`。
  新增 `CAP_NET_ADMIN` 只用于固定参数的 `nft -j list ruleset`，不存在防火墙写接口。
- systemd 单元启用 `ProtectSystem=strict`、`ProtectHome=yes`、`ProtectKernel*`、`NoNewPrivileges`、
  `RestrictNamespaces` 等；写路径显式列在 `ReadWritePaths`。

## 3. 文件与数据

- 文件接口只能访问配置的共享根目录；路径规范化、`..`、符号链接与挂载点跨越策略在 `nas-files` 中实现并有测试。
- 上传先写临时文件，校验完成后原子重命名；下载与预览走授权 API。
- 删除进入回收站；永久删除有独立端点与确认。
- SQLite 只保存配置、任务、审计索引等元数据，不保存文件内容；启用 WAL，结构变更只通过 migration。
- 磁盘格式化/分区未实现、未暴露 API；受控挂载只允许 `/data/mnt/<名称>`，参数固定 `nosuid,nodev`。

## 4. 网络变更

- 候选只允许 `.network` 文件、受控文件名、≤32 KiB；拒绝符号链接与目录穿越。
- 应用前备份旧文件与 sha256，同目录临时文件 + fsync + rename；reload + reconfigure 后 10 秒内核核对，
  失败立即恢复。
- 未确认变更由独立于 `nasd` 的 systemd 定时器在 120 秒后自动回滚；确认写入标记并停止定时器。
- 硬保护：loopback、默认路由接口、管理会话路由接口一律拒绝；无法解析管理会话路由时失败关闭。
- 应用/确认/回滚写入审计；HTTP 应用要求 `x-nas-confirm` 等于文件名。
- nftables 只读；防火墙写操作未实现，避免在缺少回滚设计时锁死管理通道。

## 5. 日志与秘密

- 密码、Token、私钥、SMB 密码不进入普通日志；SMB 密码只经 stdin 传给 `smbpasswd`。
- 运行日志接口只允许 `nasd.service` 与 `nas-privd.service`，管理员专用，固定 `journalctl` 参数与 200 行上限。
  日志可能包含用户名、IP 与操作目标，属于管理员可见信息，不写入审计之外的额外副本。
- 审计记录操作者、动作、目标、结果、来源 IP 与时间；审计写入失败只记运行日志，不阻断业务。

## 6. 已知缺口（不隐瞒）

1. **TLS 未启用**：当前局域网 HTTP；Cookie 的 `Secure` 未生效。需要用户决定证书与反向代理方案。
2. **正式 networkd 变更未演练**：M8 只在 netns 验收；部署后必须按 `DEPLOYMENT.md` §8 做受控验证。
3. **M6 语义差距**：D021 记录的三项（创建冲突 409、删除不存在共享 404、ACL `r-x` 占位）仍未收尾。
4. **浏览器候选表单输入**：无头浏览器无法用合成鼠标事件聚焦滚动后的 Canvas 文本字段；真实键盘/IME
   在 M0 已验证。M9 已为输入框补充原生无障碍标记，但尚未改为原生 `<input>` 覆盖层。
5. **无自动化渗透测试与依赖漏洞扫描**：本次只做代码审查、越权/CSRF/限速/注入路径检查；
   建议部署前在维护窗口跑 `cargo audit` 与一次外部端口扫描。
6. **公网暴露**：默认不开放；若未来开放必须补充 TLS、登录防护与网络层限速。

## 7. 复核清单

- [x] 匿名访问管理 API 一律 401；只读用户访问管理员接口 403。
- [x] 写请求跨源被拒绝；登录限速与最后管理员保护有测试。
- [x] 特权助手无任意命令入口，命令参数固定且有超时/输出上限。
- [x] 文件路径边界、符号链接、上传原子写入有测试。
- [x] 网络候选拒绝受保护接口与非法文件名；应用/回滚/确认有审计。
- [x] nftables、日志读取只读且限权。
- [ ] TLS、外部扫描、依赖漏洞扫描（部署前执行）。
