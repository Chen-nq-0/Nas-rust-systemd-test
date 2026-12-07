# ARCHITECTURE --- Rust NAS 系统架构

## 1. 架构目标

采用单机模块化单体架构，配合独立的 root
特权助手。避免过早微服务化。浏览器 UI、后端和系统集成代码使用
Rust；浏览器端通过 WebAssembly 运行 GPUI Web。

## 2. 总体结构

``` text
Browser
  │
  ├── HTML shell / static assets
  │
  ▼
GPUI Web (Rust -> WebAssembly)
  │
  ├── REST API
  └── SSE
       │
       ▼
Axum HTTP Server
       │
       ▼
nasd (unprivileged Rust process)
  ├── Auth / RBAC
  ├── Dashboard / Metrics
  ├── Files
  ├── Storage
  ├── Shares / Users
  ├── Network
  ├── Apps
  ├── Tasks
  ├── Logs / Audit
  └── SQLite
       │
       │ typed Unix Domain Socket RPC
       ▼
nas-privd (root, narrow capability surface)
  ├── approved systemd operations
  ├── mount operations
  ├── networkd configuration
  ├── user/group/ACL operations
  ├── Samba/NFS configuration operations
  └── approved external-tool adapters

Linux base:
Arch Linux · systemd · XFS · systemd-networkd · OpenSSH
Samba · NFS · Docker/Compose · nftables · smartmontools · nvme-cli
```

## 3. 进程边界

### 3.1 nasd

-   使用专用非 root 用户运行。
-   提供 HTTP API、认证、业务逻辑、任务队列、指标采集和审计。
-   负责数据库读写。
-   只能访问明确配置的共享根目录。
-   不允许任意执行 root 命令。
-   通过强类型 Unix Socket RPC 请求特权助手执行有限操作。

### 3.2 nas-privd

-   以 root 运行，接口必须窄化。
-   只提供强类型操作，例如
    `RestartApprovedService`、`ApplyNetworkConfig`、`MountFilesystem`。
-   禁止提供 `RunShell(String)`、`ExecuteCommand(String)`
    等任意命令接口。
-   校验调用方身份、操作参数、设备路径、目标路径和风险等级。
-   记录操作者、动作、目标、结果和时间。
-   对高风险操作实施二次确认机制。
-   不将秘密、密码或 Token 写入日志。

## 4. Rust 模块边界

建议按领域组织代码：

-   `nas-core`：领域模型、统一错误、配置和基础类型。
-   `nas-protocol`：前后端共享 DTO、API 响应、SSE
    事件和枚举；必须可编译到 native 与 wasm32。
-   `nas-api`：Axum 路由、认证中间件、DTO 映射和 OpenAPI。
-   `nas-auth`：登录、会话、密码哈希和 RBAC。
-   `nas-storage`：块设备、文件系统、挂载、SMART 和容量信息。
-   `nas-files`：目录浏览、文件操作、上传下载和路径安全。
-   `nas-network`：networkd、网卡、路由、防火墙及网络服务适配。
-   `nas-system`：systemd、主机信息、指标和日志。
-   `nas-shares`：Samba/NFS 配置与状态适配。
-   `nas-apps`：Docker/Compose 项目管理。
-   `nas-jobs`：后台任务队列、进度和调度。
-   `nas-audit`：安全审计事件。
-   `nas-privd`：root 特权助手。
-   `nasd`：服务入口和依赖装配。
-   `nas-web`：GPUI Web 前端。

早期可将领域模块放在 `nasd`
内部模块中，只有出现清晰边界和独立测试价值时再拆 crate。

## 5. GPUI Web 架构

### 5.1 浏览器渲染模型

-   UI 使用 GPUI Web，以 Rust 编写并编译为 WASM。
-   浏览器端以 GPUI 管理的 Canvas 绘制界面，不按传统 DOM 页面设计。
-   使用同一个 GPUI
    顶层窗口；页面、弹窗、抽屉和命令面板都在应用窗口内部管理。
-   HTML 只提供最小页面壳、Canvas 容器和必要的辅助无障碍 DOM。
-   CSS 负责页面壳、字体加载和必要的辅助层样式，不承载业务逻辑。

### 5.2 浏览器能力适配

浏览器 API 必须集中在 `nas-web::platform`：

-   文件选择：通过 Rust + `web-sys` 访问 HTML File Input / File API。
-   拖放：实现浏览器 Drag and Drop 适配。
-   下载：通过授权 API 和浏览器下载机制完成。
-   剪贴板：调用浏览器 Clipboard API，并处理权限拒绝。
-   通知：优先使用应用内通知；浏览器 Notification API 作为可选能力。
-   URL 路由：支持刷新、深链接、后退和前进。
-   字体：随 Web 构建产物提供，确保中文字符覆盖。

GPUI 桌面 API 不得被假定为 Web 平台同样可用。

### 5.3 GPU 与 WASM 约束

-   先验证目标 GPUI 上游的 Web 后端实际支持能力。
-   优先验证 WebGPU，并按所选 GPUI revision 的实现确认是否支持 WebGL2
    回退。
-   若浏览器没有可用渲染后端，显示明确的兼容性错误页面。
-   第一版使用单线程 WASM。
-   多线程 WASM 必须单独评估 SharedArrayBuffer、Atomics、COOP/COEP
    和部署环境。
-   不得在没有浏览器兼容性测试的情况下启用 threaded WASM。

### 5.4 GPUI 技术验证门槛

正式开发完整页面前，必须验证：

1.  WASM 在目标浏览器成功加载。
2.  Canvas 初始化和 GPU 渲染稳定。
3.  中文字体正常。
4.  中文输入法组合输入（IME）正常。
5.  键盘导航、焦点和触控正常。
6.  文件选择、拖放、上传和下载可用。
7.  页面缩放、窗口尺寸变化和高 DPI 显示正常。
8.  长列表滚动性能可接受。
9.  基本无障碍能力和错误兜底可用。

未通过验证，不得直接铺开所有业务页面。

## 6. API 与事件

-   REST API 统一使用 `/api/v1/` 前缀。
-   SSE 统一使用 `/events` 或明确的子路径。
-   前后端共享协议放入 `nas-protocol`。
-   所有请求和响应 DTO 与领域模型分离。
-   统一错误结构、分页、排序和过滤规则。
-   长时间任务先返回 `job_id`，随后通过 SSE 推送进度。
-   SSE 断线后自动重连，并通过任务/指标查询接口重新同步。
-   大文件上传下载使用流式或分块协议，支持取消和进度反馈。

## 7. 数据存储

SQLite 保存：

-   Web 用户和角色。
-   系统设置。
-   共享定义和应用元数据。
-   后台任务状态。
-   审计事件索引。
-   必要的 UI/系统配置。

SQLite 不保存文件内容。数据库启用 WAL，所有结构变化通过 migration 管理。

## 8. 安全边界

-   管理员首次初始化时自行设置密码，不提供默认密码。
-   密码使用 Argon2id 哈希。
-   Cookie 设置 HttpOnly、合理的 SameSite；HTTPS 部署时设置 Secure。
-   Cookie 写操作实施 CSRF 防护并校验 Origin。
-   RBAC 控制每个管理 API。
-   文件 API 仅允许访问配置的共享根目录。
-   路径校验必须防止 `..`、符号链接逃逸和挂载点越界。
-   外部命令使用固定可执行文件和参数数组，不拼接 shell 字符串。
-   外部命令设置超时、输出长度限制和退出码处理。
-   systemd unit 使用专用用户和最小权限。
-   默认只监听 LAN 管理地址或本机反向代理。

## 9. 网络变更回滚

网络配置变更必须采用事务式流程：

1.  读取并临时保存当前配置副本。
2.  生成候选配置。
3.  执行语法和逻辑校验。
4.  应用候选配置并启动回滚计时。
5.  管理员通过 Web 确认连接正常。
6.  确认后提交变更；超时未确认则自动恢复临时配置副本。

临时副本只服务于当前变更回滚，不作为备份功能或长期备份仓库。

## 10. 部署方式

-   `nasd`、`nas-privd` 使用独立 systemd unit。
-   GPUI Web WASM 和静态资源由 Axum 同源提供，或由本机受控 Web
    服务提供。
-   API、SSE 和前端资源优先同源部署，减少 CORS 与 Cookie 配置复杂度。
-   默认不启用公网监听和自动端口映射。
-   安装、升级和卸载必须提供明确步骤及失败恢复说明。
