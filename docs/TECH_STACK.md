# TECH STACK --- Rust NAS 技术栈与工具链规范

## 1. 强制原则

-   前端、后端和系统业务逻辑使用 Rust。
-   Web UI 使用 GPUI Web，编译为 WebAssembly。
-   后端使用 Axum + Tokio。
-   不引入 React、Vue、Leptos、TypeScript 或 JavaScript UI 框架。
-   不引入 Node.js、npm、pnpm、Vite、Webpack 或 esbuild。
-   所有语言环境、编译器、SDK 和开发工具版本统一由 mise 管理。
-   操作系统级依赖和原生系统库由 pacman 管理；语言工具链不得由 pacman
    管理。

## 2. 工具链管理：mise

mise 是项目唯一的语言环境和开发工具版本管理入口。

通过 mise 管理并固定版本：

-   Rust toolchain（rustc、cargo、rustfmt、clippy）。
-   `wasm32-unknown-unknown` target 对应的工具链配置。
-   GPUI Web 构建所需 CLI。
-   Trunk（若所选 GPUI Web 构建流程采用 Trunk）。
-   wasm-bindgen-cli（若构建流程需要）。
-   代码生成、格式化、测试和 lint 工具。
-   项目未来需要的其他语言运行时和开发 CLI。

要求：

-   提供 `mise.toml`。
-   本地开发和 CI 使用同一份版本配置。
-   不使用 pacman 安装 Rust/Cargo/Node/Python/Go 等项目语言运行时。
-   不通过手工下载二进制绕过 mise。
-   安装方式应选择 mise 支持且可锁版本的
    backend/plugin；具体配置以所选工具版本验证为准。
-   不要为了前端引入 Node.js 工具链。

pacman
仅负责系统层依赖，例如系统头文件、原生库、systemd、Samba、smartmontools、nvme-cli
等。

## 3. 前端：GPUI Web

-   GPUI：UI 组件、布局、输入、状态和绘制。
-   GPUI Web 平台支持：浏览器 WASM 运行。
-   WebAssembly target：`wasm32-unknown-unknown`。
-   `wasm-bindgen` / `web-sys`：Rust 调用浏览器 API。
-   Trunk：构建 WASM、生成浏览器加载产物并提供本地开发服务器。
-   CSS：页面壳、字体和必要辅助 DOM 的样式。
-   SVG：图标和静态矢量资源。
-   图表：优先使用 GPUI 自绘组件。
-   字体：项目打包中文字体与必要拉丁字体，注意字体许可证和文件体积。

### 3.1 固定上游与版本

M0 原型采用 [Zed 官方 Git 仓库](https://github.com/zed-industries/zed.git)，固定 v1.31.0 对应的完整 Git revision `d62d34e7670e83f6972ce583a54530bab66e8d9e`。Cargo 以此提交解析 GPUI 相关 crate。 [发布标签](https://api.github.com/repos/zed-industries/zed/git/ref/tags/v1.31.0)

| Crate | 上游目录 | 清单版本 | 用途 |
| --- | --- | --- | --- |
| `gpui` | `crates/gpui` | `0.2.2` | UI 核心 |
| `gpui_platform` | `crates/gpui_platform` | `0.1.0` | WASM 平台入口 |
| `gpui_web` | `crates/gpui_web` | `0.1.0` | 浏览器平台实现 |
| `gpui_wgpu` | `crates/gpui_wgpu` | `0.1.0` | Web 渲染器 |

WASM 依赖链为 `gpui_platform → gpui_web → gpui_wgpu`。Zed 根清单通过工作区路径解析这些 crate，并单独固定第三方 `wgpu` 引擎。`gpui_wgpu` 在 WASM 上保留 `wgpu` 默认的 `webgpu` 特性，并启用 `webgl`。 [Zed 根清单](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/Cargo.toml#L376-L387) [核心清单](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui/Cargo.toml#L1-L20) [平台依赖](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_platform/Cargo.toml#L79-L81) [Web 清单](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/Cargo.toml#L12-L43) [渲染特性](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_wgpu/Cargo.toml#L44-L54) [wgpu 固定版本](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/Cargo.toml#L1018)

四个 GPUI crate 的清单均声明 Apache-2.0。Zed 代码主要使用 GPL-3.0-or-later，分发原型时仍须核查实际依赖及随包字体的许可。GPUI 处于 1.0 之前，API 可能有破坏性变化。 [Zed 许可](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/README.md#L32) [GPUI 维护状态](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui/README.md#L8)

### 3.2 单线程原型构建

固定提交的上游 CI 已通过 `check_wasm`。该任务在 Zed 工作区使用 nightly 和 atomics 等参数，执行 `cargo -Zbuild-std=std,panic_abort check --target wasm32-unknown-unknown -p gpui_platform -p cloud_api_client`。上游 `hello_web` 画廊提供 Trunk 和 Rust 入口示例，它使用多线程配置、COOP/COEP 和手写画廊脚本。NAS 原型已用稳定 Rust 完成单线程 WASM 编译检查与离线 release 构建。 [成功的 CI](https://github.com/zed-industries/zed/actions/runs/46910643557/job/143565681528) [CI 命令](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/.github/workflows/run_tests.yml#L694-L707) [上游示例](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/examples/hello_web)

项目根目录的 `mise.toml` 声明以下工具版本，供本地开发和 CI 共用。Trunk 使用 Rust WASM 构建工具的显式 backend。 [Zed Rust 工具链](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/rust-toolchain.toml) [mise Rust](https://mise.jdx.dev/lang/rust.html) [mise Trunk 注册项](https://github.com/jdx/mise/blob/v2026.12.4/registry/trunk-rs.toml) [mise Cargo backend](https://mise.jdx.dev/dev-tools/backends/cargo.html)

```toml
[tools]
rust = { version = "1.100.0", profile = "minimal", components = ["rustfmt", "clippy"], targets = ["wasm32-unknown-unknown"] }
"github:trunk-rs/trunk" = "0.22.2"
"cargo:wasm-bindgen-cli" = { version = "0.2.129", locked = true }
```

`nas-web` 的浏览器目标使用下列核心依赖。若直接使用 `gpui_web` 或 `gpui_wgpu`，沿用同一个 Git URL 和 `rev`，并关闭默认特性。上游的 Web 平台及 Web 后端 crate 默认开启 `multithreaded`，Zed 的工作区依赖声明为传递边关闭了默认特性。后续按本项目实际解析的依赖图确认这一点。 [工作区声明](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/Cargo.toml#L376-L387) [平台特性](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_platform/Cargo.toml#L15-L23) [Web 特性](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/Cargo.toml#L12-L14) [wasm-bindgen 锁定版本](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/Cargo.lock#L20082-L20084)

```toml
[target.'cfg(target_arch = "wasm32")'.dependencies]
gpui = { git = "https://github.com/zed-industries/zed.git", rev = "d62d34e7670e83f6972ce583a54530bab66e8d9e", default-features = false }
gpui_platform = { git = "https://github.com/zed-industries/zed.git", rev = "d62d34e7670e83f6972ce583a54530bab66e8d9e", default-features = false }
wasm-bindgen = "=0.2.129"
```

1.  原型使用 `#![no_main]` 和 `#[wasm_bindgen(start)]` 作为 WASM 入口。先调用 `gpui_platform::web_init()`，再用 `gpui_platform::single_threaded_web()` 运行应用。启动时从 Rust 注册随包字体并调用一次 `open_window`。单线程路径使用预编译目标标准库，无需共享内存构建参数和 COOP/COEP。 [Rust 示例入口](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui/examples/hello_world.rs#L95-L127) [单线程入口](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_platform/src/gpui_platform.rs#L46-L59) [线程分发器](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/src/dispatcher.rs#L158-L187)
2.  最小 HTML 壳声明 `<link data-trunk rel="rust" data-bin="nas-web" data-bindgen-target="web" data-wasm-opt="0">`，由 Trunk 和 wasm-bindgen 生成浏览器加载代码。`data-wasm-opt="0"` 避免额外下载 Binaryen。在 `Trunk.toml` 的 `[tools]` 中设置 `wasm_bindgen = "0.2.129"`，构建时用离线选项约束 Trunk 使用 `PATH` 上安装的同版 CLI。 [Trunk Rust 资源](https://github.com/trunk-rs/trunk/blob/v0.22.2/guide/src/assets/index.md#L15-L37) [工具查找](https://github.com/trunk-rs/trunk/blob/v0.22.2/src/tools.rs#L321-L370)
3.  在 NAS 原型目录通过项目配置安装工具。先安装 Rust 和 Trunk，再让 mise 的 Cargo backend 使用已安装的 Cargo 按发行包锁文件编译 wasm-bindgen CLI。非交互 SSH 使用普通账号下的 mise 绝对路径。 [项目 mise.toml](../rust-nas/mise.toml) [mise v2026.12.4](https://github.com/jdx/mise/releases/tag/v2026.12.4)

```bash
cd /home/Agonie/rust-nas
mise_bin=/home/Agonie/.local/bin/mise
"$mise_bin" --version
"$mise_bin" trust /home/Agonie/rust-nas/mise.toml
"$mise_bin" install rust github:trunk-rs/trunk
"$mise_bin" install cargo:wasm-bindgen-cli
"$mise_bin" install
"$mise_bin" ls --current

(
  export MISE_EXEC_AUTO_INSTALL=false
  "$mise_bin" exec -- rustc --version
  "$mise_bin" exec -- cargo --version
  "$mise_bin" exec -- rustfmt --version
  "$mise_bin" exec -- cargo clippy --version
  "$mise_bin" exec -- rustup target list --installed
  "$mise_bin" exec -- bash -c '
    set -eu
    target_libdir=$(rustc --print target-libdir --target wasm32-unknown-unknown)
    set -- "$target_libdir"/libstd-*.rlib
    test -s "$1"
    printf "%s\n" "$1"
  '
  "$mise_bin" exec -- trunk --version
  "$mise_bin" exec -- wasm-bindgen --version
  "$mise_bin" which trunk
  "$mise_bin" which wasm-bindgen
  "$mise_bin" exec -- bash -c 'command -v trunk && command -v wasm-bindgen'
)
```

2026-12-07 在 Arch Linux x86_64 NAS 上以 `Agonie`（UID 1000）执行。Rust 和 Trunk 安装退出码为 `0`。wasm-bindgen CLI 编译完成后，`mise install cargo:wasm-bindgen-cli` 和 `mise install` 均退出 `0`，确认固定版本已安装。全部核验命令退出码为 `0`。

| 检查项 | NAS 实测结果 |
| --- | --- |
| mise | `2026.12.4 linux-x64 (2026-12-06)` |
| Rust 编译器 | `rustc 1.100.0 (0ef1bc386 2026-11-09)` |
| Cargo | `cargo 1.100.0 (3acc79c0c 2026-11-05)` |
| 格式化和静态检查 | `rustfmt 1.11.0-stable (0ef1bc3860 2026-11-09)`、`clippy 0.1.100 (0ef1bc3860 2026-11-09)` |
| Rust 目标与 WASM 标准库 | `wasm32-unknown-unknown`、`x86_64-unknown-linux-gnu`。在 Rust 1.100.0 的 WASM 目标目录中确认 `libstd-13f02d346f975d75.rlib` 为非空文件。 |
| Trunk | `trunk 0.22.2`，`/home/Agonie/.local/share/mise/installs/github-trunk-rs-trunk/0.22.2/trunk` |
| wasm-bindgen CLI | `wasm-bindgen 0.2.129`，`/home/Agonie/.local/share/mise/installs/cargo-wasm-bindgen-cli/0.2.129/bin/wasm-bindgen` |

两条 CLI 在 `mise exec` 环境中的路径都与 `mise which` 一致。`nas-web` 位于 `crates/nas-web`，使用根 Cargo Workspace 的锁文件。 [前端清单](../rust-nas/crates/nas-web/Cargo.toml) [根锁文件](../rust-nas/Cargo.lock)

首次构建时先运行 `cargo fetch --locked`，预取全平台依赖。Trunk 0.22.2 在编译前调用全平台 `cargo metadata`，构建时设置 `CARGO_NET_OFFLINE=true`，让该调用也使用本地缓存。 [Trunk 元数据调用](https://github.com/trunk-rs/trunk/blob/v0.22.2/src/config/manifest.rs#L18-L28)

```bash
cd /home/Agonie/rust-nas
mise_bin=/home/Agonie/.local/bin/mise
MISE_EXEC_AUTO_INSTALL=false "$mise_bin" exec -- cargo fetch --locked

(
  set -e
  export MISE_EXEC_AUTO_INSTALL=false CARGO_NET_OFFLINE=true
  "$mise_bin" exec -- cargo fmt --all -- --check
  "$mise_bin" exec -- cargo metadata --locked --format-version 1 >/dev/null
  "$mise_bin" exec -- cargo tree --locked -p nas-web --target wasm32-unknown-unknown -e normal,build,features
  "$mise_bin" exec -- cargo check --locked -p nas-web --target wasm32-unknown-unknown
  "$mise_bin" exec -- cargo clippy --locked --workspace --all-targets -- -D warnings
  "$mise_bin" exec -- cargo clippy --locked -p nas-web --target wasm32-unknown-unknown -- -D warnings
  "$mise_bin" exec -- cargo test --locked --workspace
  lock_before=$(sha256sum Cargo.lock)
  (
    cd crates/nas-web
    "$mise_bin" exec -- trunk build --release --locked --offline
  )
  test "$lock_before" = "$(sha256sum Cargo.lock)"
)
```

NAS 的 WASM 依赖图确认 `gpui_web/multithreaded` 与 `scheduler/wasm-threads` 均关闭，`wasm_thread` 未参与构建，`wgpu` 同时启用 `webgpu` 与 `webgl`，`wasm-bindgen` 解析到 `0.2.129`。根工作区的 `[patch.crates-io]` 沿用 Zed 为 `scheduler` 固定的 `async-task` waker 修复。锁文件解析到该 Git 提交的 `async-task` 4.7.1。重新生成锁文件时核对补丁的 Git 来源。 [Cargo 特性合并](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification) [上游依赖补丁](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/Cargo.toml#L1048-L1056) [调度器清单](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/scheduler/Cargo.toml#L15-L31)

Canvas 上的 `Rust NAS` 文本使用由 Rust 注册的 IBM Plex Sans Regular 3.005。字体沿用固定 Zed revision 的样例资源，SIL OFL 1.1 文本随 release 产物发布。 [字体来源](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf) [字体许可](../rust-nas/crates/nas-web/assets/fonts/IBM-Plex-Sans-OFL.txt)

2026-12-07 在 Arch Linux x86_64 NAS 上通过了格式检查、WASM 编译检查、原生及 WASM Clippy、原生测试命令和离线 Trunk release 构建。原生测试运行了 0 个用例。核验了 release 页面引用的生成脚本和 WASM 模块、WASM 模块头、复制的字体许可，以及构建前后锁文件摘要。中文字体与 IME 验收时的 WASM 产物为 15,490,692 字节（2026-12-07 加入中文字体与文本输入控件后的构建，其中随包中文字体 2,522,468 字节）。 [release 入口](../rust-nas/crates/nas-web/dist/index.html)

### 3.3 浏览器启动与验收

该 revision 的 Web 平台管理一个 GPUI 顶层窗口和一个活动 Canvas。`Auto` 先探测并初始化 WebGPU。探测或初始化失败时会移除原 Canvas，在新 Canvas 上尝试 WebGL2。两个后端均初始化失败时，平台写入日志、标记渲染不可用，并尝试向页面追加可读提示。原型通过 Rust 在 HTML 状态区显示字体注册和 `open_window` 错误。窗口创建成功后撤下启动提示。WASM 加载与首帧表现已在 Chrome 158 中验证，见下。 [自动回退](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/src/platform.rs#L230-L297) [窗口管理](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/src/platform.rs#L383-L448) [启动错误](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/src/platform.rs#L330-L350) [页面提示](https://github.com/zed-industries/zed/blob/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_web/src/platform.rs#L823-L836)

2026-12-07 在 Chrome 158.0.8127.108（Windows 客户端，NVIDIA RTX 5070 Ti Laptop / ANGLE Direct3D11）上，由本机 CDP 脚本驱动真实浏览器完成启动验收；服务端为 NAS 上的 `trunk serve --release --locked --offline`，响应头不含 COOP/COEP。 [验收记录](../acceptance/2026-12-07-browser-startup.md)

| 场景 | 条件 | 实测结果 |
| --- | --- | --- |
| Auto（LAN HTTP） | 非安全上下文，默认参数 | WebGPU 探测无适配器后回退 WebGL2：`requested=WebGl, selected=Gl`；单 Canvas 1649×920 后备缓冲，首帧可见 |
| WebGPU | `--unsafely-treat-insecure-origin-as-secure` 构造安全上下文 | `requested=WebGpu, selected=BrowserWebGpu`；单 Canvas，首帧可见 |
| 无 GPU | `--disable-gpu --disable-software-rasterizer` | 两个后端均失败，状态区显示中文错误并设 `role="alert"`；无 Canvas，无假首帧 |
| 跨源隔离 | 预览无 COOP/COEP 响应头 | `crossOriginIsolated === false` 时单线程正常运行 |

- WebGPU 只在安全上下文可用。LAN 明文 HTTP 只能使用 WebGL2，其 `limits` 不含 storage buffer 与 compute，且 `dual_source_blending=false` 会关闭亚像素抗锯齿。生产部署若要使用 WebGPU，需要 HTTPS 或 localhost 访问。
- GPUI Web 在图形初始化失败时不会运行应用闭包，页面会一直停留在启动提示。原型现在于 `nas-web::platform` 注册 8 秒一次性检查：若启动提示仍在且没有 Canvas，则替换为可读的中文错误说明；成功打开窗口时沿用原有的清除逻辑。
- 启动检查需要从 Rust 注册一次性定时器，`nas-web` 因此新增直接依赖 `js-sys` 0.3。锁文件解析为已存在的 0.3.106，未引入新版本。
- Chrome 158 忽略 `--disable-webgpu`，无法单独构造“仅 WebGL2 偏好”的构建；WebGL2 的显式初始化由 Auto 回退路径覆盖并记录在日志中。


### 3.4 中文字体与文本输入（2026-12-07）

原型现包含一个基于 `EntityInputHandler` + `ElementInputHandler` 的单行文本控件（`nas-web/src/input.rs`），
启动后自动聚焦；浏览器端 IME 由 `gpui_web` 的隐藏 `<textarea>` 承接，业务代码不直接操作 DOM。
字体在启动时用一次 `TextSystem::add_fonts` 注册 IBM Plex Sans 与 Noto Sans SC，根元素通过
`FontFallbacks::from_fonts(["Noto Sans SC"])` 建立拉丁→中文的回退链。

| 项目 | 值 |
| --- | --- |
| 中文字体 | `assets/fonts/NotoSansSC-Regular.ttf`，2,522,468 字节，8,248 字形，SIL OFL 1.1 |
| 字体来源 | Google Fonts `chinese-simplified` 子集（legacy UA 获取 TrueType），仅重写 `name` 表以恢复“Noto Sans SC”家族名 |
| 复现脚本 | `scripts/vendor_noto_sans_sc.py`（下载、改名、写出许可） |
| 新增直接依赖 | `unicode-segmentation` 1（锁文件 1.13.3，用于字素边界）；`js-sys` 0.3（启动检查定时器） |

Chrome 158 实测（有头真实 GPU 与无头各一轮，结果一致）：

| 阶段 | 观测 |
| --- | --- |
| 首屏 | Canvas 1 个，启动提示已移除，`textarea` 1 个且为活动元素，占位提示与光标正常 |
| 组合 | `imeSetComposition` 写入“你好”→ 画布显示带下划线的组合文本；候选更新为“你好世界”后仍正确 |
| 提交 | `insertText` 提交后显示“你好世界”，无重复、无残留下划线 |
| 混排 | 追加 “ Rust NAS 2026”后中英文字形均正常，控制台无缺字告警 |

- 字体为常用子集，生僻字可能缺字；正式产品需要完整字形或按需子集方案。字体经 `include_bytes!` 内嵌，WASM 因此增至 15.49MB，后续再评估按需加载。
- CDP 走的是浏览器 IME 管线，真实操作系统输入法（如微软拼音候选窗）建议手工确认一次。

### 3.5 输入与基础无障碍

GPUI 维护可见界面和输入状态。Rust 浏览器适配为导航与按钮提供位置同步的原生语义控件，用浏览器的 Tab 顺序和激活行为处理键盘操作。浏览器的 IME 文本镜像获得可访问名称。Canvas 的绘制坐标为原生控件的可见焦点环定位，导航获得焦点后，GPUI 收起文本插入光标。

2026-12-07 在 Windows Chrome 158.0.8127.108 验收。 [浏览器记录](../acceptance/m0-interaction/interaction.json)

| 项目 | 实测结果 |
| --- | --- |
| 键盘 | Tab 和 Shift+Tab 双向遍历概览、文件、存储、输入框。Enter 打开文件页。方向键、单汉字退格、全选和删除结果正确。 [焦点截图](../acceptance/m0-interaction/keyboard-focus.png) |
| 鼠标与触控 | 点击输入框两侧将光标移至末尾和开头。Chrome 模拟触摸可聚焦、输入、移动光标并打开文件页。 |
| 窄屏与高 DPI | 在 390×844 CSS 像素、DPR 2 下，单 Canvas 后备缓冲为 780×1688。文件导航和文本输入分别为 58×48 和 358×50 CSS 像素。 [窄屏截图](../acceptance/m0-interaction/touch-390.png) |
| 页面缩放 | Chrome 实际页面缩放 200%，634×319 CSS 像素 Canvas，主要控件完整可见。 [缩放截图](../acceptance/m0-interaction/zoom-200.png) |
| 基础无障碍 | 浏览器可访问性树可读到主区域、导航、标题、命名的输入框和文件操作按钮，焦点可见。`prefers-reduced-motion: reduce` 下界面可操作，当前原型无自定义动效。 |

触控结果来自桌面 Chrome 的移动设备模拟。实体触屏、系统软键盘和独立屏幕阅读器的播报体验待设备专项验证。

### 3.6 浏览器文件传输

文件页通过 Rust 创建的浏览器文件入口获取 `File`，也接受用户拖入的单个文件。选中后可显式上传。Fetch 直接传递 `File`，WASM 不复制文件内容。下载通过同源响应的 `Content-Disposition: attachment` 交给浏览器保存。

项目内独立的 [M0 测试服务](../rust-nas/acceptance/m0-transfer-fixture/Cargo.toml) 通过 Axum 同源提供 Trunk release 和两条测试地址。上传按请求体分块计算 FNV-1a，最多接收 1 MiB，读取时限 15 秒。下载响应为固定样本。测试服务无需运行特权进程，且不会写入上传内容。

```bash
cd /home/Agonie/rust-nas
mise_bin=/home/Agonie/.local/bin/mise
# 首次预取测试服务依赖，然后按锁文件离线构建。
"$mise_bin" exec -- cargo fetch --locked --manifest-path acceptance/m0-transfer-fixture/Cargo.toml
"$mise_bin" exec -- cargo build --release --offline --locked --manifest-path acceptance/m0-transfer-fixture/Cargo.toml
acceptance/m0-transfer-fixture/target/release/m0-transfer-fixture 127.0.0.1:8080 crates/nas-web/dist
```

2026-12-07 在 Windows Chrome 158.0.8127.108 验收。 [实测原始记录](../acceptance/m0-transfer/transfer.json)

| 场景 | 实测结果 |
| --- | --- |
| 浏览器文件选择 | 原生选择入口取得 98,304 字节文件，同源上传返回 HTTP 200 和本地一致的摘要 `400fe25ebd787f91`。 |
| 浏览器拖放 | Chrome 注入带本机样本的拖放事件，取得 28 字节文件。同源上传回执摘要 `48023151b53ba8d4` 正确。 |
| 文件大小检查 | 1,048,577 字节文件使上传入口禁用，直接向测试服务提交同样大小的请求返回 HTTP 413。 |
| 键盘下载 | Tab、Enter 激活下载。`rust-nas-check.txt` 保存到本机，55 字节 UTF-8 内容完整且一致。 |

测试服务独立于后续 `nasd` 文件 API。正式文件中心的授权、上传任务、恢复和数据持久化按路线图开发。

### 3.7 URL 路由

单 Canvas 通过 URL 片段切换 `#/`、`#/files` 和 `#/storage`。没有片段时打开概览。无效片段在当前历史位置替换为 `#/`。应用从浏览器 URL 同步页面标题、原生导航的 `aria-current` 和当前页面的可聚焦控件。片段由浏览器处理，静态服务直接返回同一入口。

2026-12-07 在 Chrome 158.0.8127.108 验证了文件页与存储页直达、文件页的完整刷新、鼠标及键盘导航、双向历史遍历和同一路由重复激活。无效路由替换后，后退回到前一个有效页面。离开文件页时，若焦点原在文件操作上，则移到当前导航链接。全程保留单 Canvas。 [历史与焦点记录](../acceptance/m0-routing/routing.json)

### 3.8 M0 浏览器兼容矩阵

2026-12-07 验收使用 NAS 生成的同一份单线程 Trunk release。WASM 为 15,671,796 字节，SHA-256 为 `0223d7c7b8ef5fd7b078eb0de57090fa2bdfde4f06967c90a7d245299e157471`。`Cargo.lock` 在离线 release 构建前后摘要一致。依赖图同时启用 WebGPU 和 WebGL，WASM 线程功能关闭。预览响应未发送 COOP/COEP。 [release 入口](../rust-nas/crates/nas-web/dist/index.html)

| 浏览器及条件 | 实测结果 |
| --- | --- |
| Windows Chrome 158.0.8127.108，LAN HTTP | Auto 回退到 WebGL2，ANGLE / NVIDIA RTX 5070 Ti Laptop / D3D11。`crossOriginIsolated=false` 时绘制单 Canvas，中文组合、提交和中英混排通过。 [日志](../acceptance/m0-final/webgl2/browser.json) [画面](../acceptance/m0-final/webgl2/committed.png) |
| 同版本 Chrome，隔离配置中将预览地址作为安全上下文 | `requested=WebGpu, selected=BrowserWebGpu`。`crossOriginIsolated=false` 时绘制单 Canvas，中文输入回归通过。 [日志](../acceptance/m0-final/webgpu/browser.json) |
| 同版本 Chrome，无头，关闭 GPU 和软件光栅化 | 两个后端均失败。约 8 秒后页面显示可读的中文提示和 `role="alert"`。 [日志](../acceptance/m0-final/no-gpu/browser.json) [画面](../acceptance/m0-final/no-gpu/no-gpu.png) |
| 同版本 Chrome，200% 页面缩放、DPR 2 和窄屏触控模拟 | 主要操作可见且可达。键盘、鼠标、触控和基础无障碍回归通过。Windows UI Automation 能读取文本输入框、导航分组和链接。 [记录](../acceptance/m0-final/interaction-regression/interaction.json) [Windows 语义](../acceptance/m0-final/webgl2/browser.json) |
| 同版本 Chrome，同源预览 | 文件选择、拖放、上传、超限和键盘下载通过最终产物回归。深链接、刷新、前进和后退已验收。 [文件记录](../acceptance/m0-final/transfer-regression/transfer.json) [路由记录](../acceptance/m0-routing/routing.json) |
| Edge、Firefox、Safari、实体 iOS 与 Android | 待专项验收。 |

WebGPU 场景使用 Chrome 测试参数 `--unsafely-treat-insecure-origin-as-secure=http://192.168.8.170:8080`。正式部署应按项目架构使用 HTTPS。Chrome 双后端失败场景另使用 `--disable-gpu --disable-software-rasterizer`。LAN HTTP 下实测采用 WebGL2，该后端关闭亚像素抗锯齿。

IME 由 CDP 驱动浏览器的组合和提交管线。实体触屏、系统软键盘、Windows 输入法的候选窗及独立读屏器的语音播报仍待对应环境验证。中文字体为常用子集，生僻字覆盖有限。文件服务验证限于同源小文件测试。

复验时在 NAS 按前述方式运行同源测试服务。从 [验收脚本目录](../acceptance/m0-final/scripts/) 取得 PowerShell 7 脚本，在 Windows Chrome 客户端运行。`check-browser-matrix.ps1` 支持 `WebGL2`、`WebGPU`、`NoGPU` 三种模式。另有 `check-interaction.ps1`、`check-transfer.ps1` 和 `check-routing.ps1`。运行交互验收时设置 `NAS_CHROME_FLAGS=--force-device-scale-factor=2`，并以独立 Chrome 配置验证真实页面缩放。

```powershell
$preview = 'http://192.168.8.170:8080/'
.\check-browser-matrix.ps1 -Url $preview -Mode WebGL2 -OutDir "$env:TEMP\nas-m0-webgl2"
.\check-transfer.ps1 -Url $preview -OutDir "$env:TEMP\nas-m0-transfer"
.\check-routing.ps1 -Url $preview -OutDir "$env:TEMP\nas-m0-routing"
$env:NAS_CHROME_FLAGS = '--force-device-scale-factor=2'
.\check-interaction.ps1 -Url $preview -OutDir "$env:TEMP\nas-m0-interaction"
Remove-Item Env:NAS_CHROME_FLAGS
```

## 4. 后端

-   HTTP：Axum。
-   异步运行时：Tokio。
-   中间件：Tower、tower-http。
-   序列化：Serde。
-   数据库：SQLx + SQLite。
-   日志与追踪：tracing、tracing-subscriber。
-   API 文档：utoipa（如项目采用 OpenAPI）。
-   systemd 集成：优先评估 D-Bus / zbus；对特权操作通过窄化的
    `nas-privd`。
-   文件 I/O：Tokio 与标准库，使用流式处理。
-   认证：Argon2id 密码哈希、安全 Cookie 和服务端会话。
-   统一错误模型：区分输入错误、认证错误、授权错误、系统错误和可重试错误。

## 5. 系统集成

  能力              方案
  ----------------- -------------------------
  操作系统          Arch Linux
  init / 服务管理   systemd
  引导              GRUB
  文件系统          XFS
  网络配置          systemd-networkd
  远程终端维护      OpenSSH
  基础工具          GNU Coreutils
  SMB               Samba
  NFS               Linux NFS 服务
  容器              已取消（M7 不实现，不使用 Docker/Compose）
  防火墙            nftables
  SATA/SAS 健康     smartmontools
  NVMe 健康         nvme-cli
  数据库            SQLite

不要自行实现 SMB、NFS、SSH 或 Linux 文件系统；不引入容器运行时。

## 6. 前端交互约束

-   主要界面由 GPUI Canvas 渲染。
-   不使用 DOM UI 组件库。
-   文件选择、拖放、下载、剪贴板和通知通过 Rust 浏览器平台适配实现。
-   中文输入法、键盘焦点、触控、缩放和无障碍必须进行真实浏览器测试。
-   第一版单线程 WASM。
-   图表、大列表和树形目录必须考虑性能。
-   动画以状态反馈为主，支持减少动态效果。

## 7. 依赖管理

-   主项目通过根 Cargo Workspace 管理 crate，共享根 `Cargo.lock`。提交时纳入锁文件，构建时使用 `--locked`。
-   GPUI Git 依赖必须锁定 revision，不得跟随不固定的分支头。
-   新增 crate 前说明功能必要性、维护状态、许可证和 WASM 兼容性。
-   不因一个小组件引入重量级依赖。
-   避免多个库重复实现同一能力。

### 7.1 M1 Cargo Workspace

根 `Cargo.toml` 使用 resolver 3，当前成员为 `crates/nas-core`、`crates/nas-protocol`、`crates/nas-api`、`crates/nasd`、`crates/nas-web`，共享根 `Cargo.toml`、`Cargo.lock` 与 `target/`。从项目根运行 Cargo 检查，编译产物由根 `target/` 管理。从 `crates/nas-web` 运行 Trunk，release 仍输出到 `crates/nas-web/dist/`。M0 文件传输验收服务通过 `exclude` 显式排除，继续使用自己的清单、锁文件及构建命令。 [根清单](../rust-nas/Cargo.toml) [根锁文件](../rust-nas/Cargo.lock) [独立测试服务](../rust-nas/acceptance/m0-transfer-fixture/Cargo.toml)

2026-12-07 在 NAS 验证了工作区成员和输出路径。`nas-web` 原锁文件已原样迁移至根目录，WASM 的依赖与特性树和迁移前逐项一致。工作区 `cargo check`、格式检查、原生及 WASM Clippy、WASM 编译检查、离线 Trunk release 和独立测试服务构建均通过。原生测试命令通过，运行 0 个用例。 [构建命令](#32-单线程原型构建)

重建后的 WASM 为 15,671,854 字节，SHA-256 为 `e639f4db485bc8bfc0fe0285dc3590f7e883e1d57add8394621878f42332a7fa`。Windows Chrome 158.0.8127.108 对该产物通过 WebGPU、WebGL2、双后端故障提示、中文 IME、键盘与触控模拟、缩放、基础无障碍、同源文件传输和浏览器历史回归。 [浏览器记录](../acceptance/m1-workspace/)

### 7.2 固定工具链的干净环境复现

2026-12-07 在 NAS 的 Arch Linux x86_64 上，从空的 mise 数据、缓存、状态和配置目录，以及独立的 `CARGO_HOME`、`RUSTUP_HOME` 安装。使用项目根 `mise.toml` 与 mise 2026.12.4，实际执行路径均位于隔离目录内。复现了 Rust/Cargo 1.100.0、rustfmt 1.11.0-stable、Clippy 0.1.100、Trunk 0.22.2、wasm-bindgen CLI 0.2.129 和 `wasm32-unknown-unknown` 标准库。最小 Rust 程序成功编译为带正确模块头的 WASM。 [工具链清单](../rust-nas/mise.toml) [安装步骤](#32-单线程原型构建)

### 7.3 M1 crate 边界

`nas-core` 负责进程配置，`nas-protocol` 定义可在 native 和 `wasm32-unknown-unknown` 使用的 Serde 健康检查类型，`nas-api` 承载 HTTP 路由，`nasd` 装配主服务，`nas-web` 提供 GPUI Web 界面。五个 crate 共用根清单的版本、edition 和锁文件。已在 NAS 验证工作区格式、原生 Clippy、测试命令和共享协议的 WASM 编译。 [工作区清单](../rust-nas/Cargo.toml)

### 7.4 M1 健康检查与 OpenAPI

`nasd` 使用 Tokio 驱动 Axum 0.8.9，默认监听 `127.0.0.1:8080`。`GET /api/v1/health` 返回 `{"status":"ok","version":"0.1.0"}`。`GET /api/v1/openapi.json` 由 utoipa 5.5.0 根据同一份健康检查 DTO 生成。`nas-protocol` 的 OpenAPI 派生通过 Cargo feature 按需启用。已执行原生契约测试，并在 NAS 的普通用户进程中验证了默认监听、HTTP 响应和 SIGTERM 停止。 [API 源码](../rust-nas/crates/nas-api/src/lib.rs)

### 7.5 M1 应用壳与同源服务

GPUI Web 使用桌面侧栏、顶部连接状态和内容区，在视口宽度低于 720 CSS 像素时把导航放到顶部。设置 `NASD_WEB_DIST` 后，`nasd` 同源提供 Trunk release 与健康检查，浏览器从真实响应显示连接状态和主服务版本。M0 文件传输服务仍可在同一个前端产物中打开验收模式。

在 Windows Chrome 158 实测了单 Canvas、同源健康请求、键盘导航、390 CSS 像素触控布局及健康请求失败提示。独立验收服务通过 M0 的 WebGPU、WebGL2、GPU 失败提示、中文 IME、缩放、无障碍、文件传输与路由回归。 [原始记录](../acceptance/m1-shell/) [桌面截图](../acceptance/m1-shell/desktop.png) [窄屏截图](../acceptance/m1-shell/mobile.png)

### 7.6 M1 SQLite 连接与迁移

`nasd` 通过 SQLx 0.9.1 连接 SQLite，启用 WAL、外键和 5 秒忙等待。SQLite 随原生二进制编译，WASM 依赖图无需 SQLx。应用启动时嵌入迁移文件并先执行 migration，再接收 HTTP 请求。默认数据位于工作目录的 `.nasd/nasd.sqlite3`，开发或部署可通过 `NASD_DB_PATH` 指定路径。

首个迁移创建 `app_settings`。健康检查对连接池执行带 2 秒上限的 SQLite 查询。测试覆盖空库迁移、事务写入、重启后读取、已应用迁移保持一条记录，以及数据库不可用时返回 HTTP 503。另在 NAS 上用临时 SQLite 文件驱动实际 `nasd` 停止和重启，数据保持且 `PRAGMA quick_check` 返回 `ok`。 [迁移文件](../rust-nas/migrations/0001_app_settings.sql) [连接初始化](../rust-nas/crates/nasd/src/database.rs)

### 7.7 M1 日志与 HTTP 错误

`nasd` 通过 tracing 和 tracing-subscriber 0.3.23 输出 JSON 日志，默认等级为 `info`，可通过 `RUST_LOG` 配置过滤。实测了普通用户进程的启动、无效配置退出和 SIGTERM 停止日志。

`/api/v1` 的未知资源、错误方法及数据库不可用分别返回 404、405、503。响应采用 `{"error":{"code":"not_found","message":"未找到请求的 API"}}` 结构。机器可读代码为 `not_found`、`method_not_allowed` 和 `service_unavailable`，健康检查的 503 在生成的 OpenAPI 中引用同一响应类型。底层 SQLite 错误用于服务端日志，客户端收到可操作的简短说明。测试覆盖三个状态码及响应结构。 [共享类型](../rust-nas/crates/nas-protocol/src/lib.rs) [错误映射](../rust-nas/crates/nas-api/src/error.rs)

### 7.8 M1 开发与 release 流程

项目根 `mise run check` 运行格式检查、原生与 WASM Clippy、工作区测试和 WASM 编译检查。`mise run dev` 构建 Web 后启动同源开发预览。`mise run release` 生成 `target/release/nasd` 和 `crates/nas-web/dist/`。各入口按根锁文件预取依赖，后续 Web 构建使用离线模式。Arch GitHub Actions 工作流调用同样的 `check` 与 `release` 任务。

NAS 已实际执行这三个入口，并通过 `mise run dev` 启动的服务核对健康响应及页面 MIME 类型。release 构建前后根锁文件摘要一致。2026-12-07 接入 GitHub 后，首次工作流运行成功。 [开发入口](../rust-nas/README.md) [CI 定义](../rust-nas/.github/workflows/ci.yml) [首次 CI](https://github.com/Chen-nq-0/Nas-rust-systemd-test/actions/runs/47856193802)

### 7.9 M1 systemd unit 草案

`deploy/systemd/nasd.service` 使用动态的 `nasd` 账号、私有数据目录和最小权限。运行默认值为 `127.0.0.1:8080`、`/var/lib/rust-nas/nasd.sqlite3`、`/usr/share/rust-nas/web`。部署预留 `/usr/lib/rust-nas/nasd` 和可选的 `/etc/rust-nas/nasd.env`，配置示例随项目保存。

已将 release、unit 与配置文件复制到临时安装目录，在校验副本中把 `ExecStart` 指向该二进制并通过 `systemd-analyze verify`。在 NAS 普通用户的临时服务会话中运行同一二进制，验证了同源页面、健康 API、SQLite 文件权限 `0600` 和 SIGTERM 停止。 [unit 草案](../rust-nas/deploy/systemd/nasd.service) [配置示例](../rust-nas/deploy/config/nasd.env.example)

### 7.10 M1 验收汇总

2026-12-07 在 NAS 的 Arch Linux x86_64 上，从只含源码与锁文件的副本、空的 mise/Cargo/Rustup 目录和空的 `target/`、`crates/nas-web/dist/` 执行 `mise run check` 与 `mise run release`，生成 8.0 MiB 的 `nasd` 与约 15 MiB 的同源 release，锁文件摘要未变。依赖来自共享的只读缓存，工具版本由 `mise.toml` 固定。 [隔离构建日志](../acceptance/m1-final/isolated-build.log) [release 摘要](../acceptance/m1-final/release.sha256)

同一份 release 交给普通用户临时服务运行后，`GET /api/v1/health` 返回 `{"status":"ok","version":"0.1.0"}`，未知 API 返回 JSON 404，SQLite 位于私有目录且文件权限为 `0600`，SIGTERM 后输出停止日志并退出。Windows Chrome 158 通过同源服务状态、桌面与 390 CSS 像素导航、键盘切换、请求失败提示，以及 M0 的 WebGPU、WebGL2、GPU 失败、中文 IME、缩放、无障碍、同源文件传输与路由回归。 [浏览器记录](../acceptance/m1-final/shell.json) [桌面截图](../acceptance/m1-final/desktop.png) [窄屏截图](../acceptance/m1-final/mobile.png)

M1 使用的直接依赖已在根工作区固定版本：Axum 0.8.9、Tokio 1.54.1、tower-http 0.7.1、SQLx 0.9.1、tracing 0.1.44、tracing-subscriber 0.3.23、utoipa 5.5.0、Serde 1.0.229、thiserror 2.0.21。`nas-protocol` 的 OpenAPI 派生仅在启用 `openapi` feature 时引入 utoipa。

已知边界：M1 验收时 GitHub Actions 工作流已通过本地 actionlint 检查，后续远程运行结果见上文。systemd unit 为草案，尚未安装到系统，也未执行 `systemctl enable`。`nas-privd`、认证与 RBAC 属于 M2。

## 8. 安全底座（M2）

### 8.1 首次初始化与管理会话

数据库新增 `system_state`、`users` 与 `sessions`。`system_state` 只有一行，初始化写入依赖主键冲突把并发初始化收敛为一次。管理员密码使用 Argon2id 默认参数（19 MiB 内存、2 次迭代、单通道）哈希，数据库只保存 PHC 字符串。会话是 32 字节随机令牌，浏览器持有明文 Cookie，数据库只保存 SHA-256 摘要，因此数据库泄露不能直接复用会话；会话有效期 12 小时，最近访问每 5 分钟更新一次，登出立即删除。

Cookie 属性固定为 `Path=/; HttpOnly; SameSite=Strict`，Detect 到 `X-Forwarded-Proto: https` 时追加 `Secure`；该头部只应在可信反向代理后使用。所有写方法在存在 `Origin` 时校验其主机与 `Host` 一致，拦截跨源请求。登录按用户名与来源地址在内存中限速，5 次失败后 5 分钟内返回 429 并带 `Retry-After`；未知用户名也会执行一次 Argon2id 验证，降低时序枚举差异。

路由和共享 DTO 已加入 `nas-protocol`：`/api/v1/auth/status`、`/bootstrap`、`/login`、`/logout`、`/me`。OpenAPI 声明 `cookieAuth` 安全方案。`nasd` 使用 `into_make_service_with_connect_info` 提供来源地址，供限速使用。 [认证实现](../rust-nas/crates/nas-api/src/auth/mod.rs) [会话存储](../rust-nas/crates/nas-api/src/auth/session.rs) [迁移](../rust-nas/migrations/0002_auth.sql) [冒烟脚本](../acceptance/m2-auth/smoke-auth.sh) [冒烟记录](../acceptance/m2-auth/smoke-auth.log)

2026-12-07 在 NAS release 构建上验证：空库状态为未初始化，bootstrap 返回 200 并建立 Cookie；重复 bootstrap 为 409；匿名 `/me` 为 401；错误密码 401；连续 5 次失败后正确密码也返回 429（`Retry-After: 299`）；跨源登录 403；登出 204 后旧 Cookie 为 401；密码列为 `$argon2id$` 前缀。单元测试覆盖上述路径、过期会话清理和 OpenAPI 契约，`mise run check` 通过。

登录限速已改为 SQLite 持久化（`login_throttle`），进程重启后仍生效。TLS 尚未由 `nasd` 终止，`Secure` 依赖反向代理声明；管理员初始化与登录页面尚未接入 GPUI 前端，当前通过 API 验收。

### 8.2 角色与权限中间件

受保护路由先经过 `access::require_session`：从 Cookie 提取会话、校验过期时间、把 `UserSummary` 放入请求扩展，失败返回统一 JSON 401。管理员接口再调用 `require_admin` 校验角色，普通用户与只读用户得到 403。用户表存储 `admin/user/readonly`，`GET/POST /api/v1/users` 目前仅管理员可用，新增用户复用 Argon2id 参数与用户名校验，重名返回 409。

2026-12-07 验收：匿名访问 `/users`、`/audit`、`/jobs`、`/system/services/...` 均为 401；只读用户列用户与创建用户均为 403；管理员可创建只读用户并登录。 [权限中间件](../rust-nas/crates/nas-api/src/access.rs) [用户接口](../rust-nas/crates/nas-api/src/users.rs)

### 8.3 审计事件

`0003_audit.sql` 新增 `audit_events`，记录时间、操作者 ID/名称、动作、目标、结果、摘要与来源 IP。当前写入点：首次初始化、登录成功/失败、登出、创建用户、创建任务。审计写入失败只记运行日志，不阻断业务；查询接口 `GET /api/v1/audit?limit=&before=` 仅管理员可用，按 ID 倒序分页。密码与令牌从不进入审计字段。

验收日志中的动作集合为 `auth.bootstrap,auth.login,job.create,user.create`，响应中检索不到明文密码。 [审计实现](../rust-nas/crates/nas-api/src/audit.rs) [迁移](../rust-nas/migrations/0003_audit.sql)

### 8.4 后台任务与 SSE

`0004_jobs.sql` 定义 `queued/running/succeeded/failed/cancelled` 状态、进度和起止时间。`POST /api/v1/jobs` 仅管理员可创建，当前注册的真实任务是 `database.optimize`（执行 SQLite `PRAGMA optimize`），任务在 Tokio 中异步运行并更新数据库。`GET /api/v1/jobs` 与 `/jobs/{id}` 供已登录用户查询，`POST /jobs/{id}/cancel` 只允许取消排队中的任务。

`GET /api/v1/events` 使用 SSE 推送 `job` 事件，连接复用 Cookie 会话；广播容量 64，事件丢失时客户端可重新拉取任务列表。SSE 每 15 秒发送 keep-alive。验收时创建任务收到 queued/running/succeeded 三个事件，任务最终进度 100。 [任务实现](../rust-nas/crates/nas-api/src/jobs.rs) [迁移](../rust-nas/migrations/0004_jobs.sql)

### 8.5 特权助手与只读系统查询

新增 `nas-privd` crate 与强类型协议模块 `nas_protocol::privd`。Socket 为长度前缀 JSON 帧，最大 64 KiB；请求枚举只有 `ping` 与 `service_status { unit }`，不存在命令字符串或 `exec` 变体。服务端用 `SO_PEERCRED` 校验对端 UID，不匹配直接返回 `unauthorized`；`unit` 只允许字母、数字与 `@ . _ - :`，禁止前导连字符。

`service_status` 用固定路径 `/usr/bin/systemctl` 和固定参数 `show --no-pager --property=LoadState,ActiveState,SubState,UnitFileState <unit>` 查询，5 秒超时并限制输出长度；`LoadState=not-found` 映射为 404。`nasd` 通过 `NASD_PRIVD_SOCKET` 连接，连接或协议失败返回 503，不伪造状态。

验收时直连 Socket 发送 `{"type":"run_command","command":"id"}` 得到 `invalid_request`，发送 `--help` 作为 unit 得到同样结果，`ping` 返回 `pong/0.1.0`；管理员经 API 查询 `systemd-journald.service` 得到真实 `active/running/static`。 [特权助手](../rust-nas/crates/nas-privd/src/main.rs) [协议](../rust-nas/crates/nas-protocol/src/privd.rs) [客户端](../rust-nas/crates/nas-api/src/system.rs)

部署草案：`nas-privd.service` 以 root 运行、`RuntimeDirectory=rust-nas`、Socket 由 `NAS_PRIVD_SOCKET_GID` 决定归属（设置后 0660，否则 0600）；`nasd.service` 改为静态 `nasd` 用户/组，读取同一 Socket。两份 unit 均通过 `systemd-analyze verify`（校验副本临时替换执行路径与用户）。2026-12-07 已经用户授权执行 `deploy/install.sh`：创建系统用户/组 `nasd`（uid 968），安装二进制到 `/usr/lib/rust-nas`、前端到 `/usr/share/rust-nas/web`、配置到 `/etc/rust-nas`、unit 到 `/etc/systemd/system`。`systemd-analyze verify` 通过，服务保持 `disabled`，验收后已停止，验收数据库已删除。实际运行确认：`nas-privd` uid 0、`nasd` uid 968，Socket `root:nasd 0660`；`CAP_CHOWN` 是 privd 唯一保留的能力，用于设置 Socket 归属；root 自身连接也因 UID 不匹配被拒绝，以 `nasd` 身份发送任意命令仍返回 `invalid_request`。 [privd unit](../rust-nas/deploy/systemd/nas-privd.service) [privd 配置](../rust-nas/deploy/config/privd.env.example) [安装脚本](../rust-nas/deploy/install.sh) [安装验收](../acceptance/m2-security/installed-verification.log)

### 8.6 M2 验收汇总

2026-12-07 在 NAS 用 release 构建启动两个独立进程（账户补全后 nas-api 单测增至 16 个）；系统安装后再次以 root `nas-privd` + `nasd` 用户验收，结果见 `installed-verification.log`：`nasd` 与 `nas-privd`，均为非 root 的普通用户，PID 独立；`mise run check` 覆盖格式、Clippy、全部单测（nas-api 12 个、nas-privd 2 个等）与 wasm32 编译。真实 HTTP 验收结果：匿名管理 API 401、跨源写 403、只读用户管理员操作 403、服务状态真实返回、缺失 unit 404、非法 unit 422、任意 RPC 拒绝、任务 SSE 三事件成功、审计可查询且无密码。 [验收脚本](../acceptance/m2-security/smoke-security.sh) [验收日志](../acceptance/m2-security/smoke-security.log)

已知边界：特权助手在验收中与 `nasd` 同 UID 运行，root 部署路径仅通过 unit 草案与语法校验验证，未安装；SSE 断线重连依赖客户端重新拉取任务；RBAC 目前只有用户创建，无改密、禁用和会话管理接口；登录与初始化页面仍待接入 GPUI。

### 8.7 账户与会话管理补全（2026-12-07）

`0005_accounts.sql` 为用户增加 `disabled`、为会话增加 `source_ip`，并新增 `login_throttle`。新增接口：

- `GET /api/v1/auth/sessions` 列出本人全部会话（含当前标记、来源 IP、创建/最近访问/过期时间）。
- `DELETE /api/v1/auth/sessions/{id}` 撤销本人指定会话；撤销当前会话时同时清除 Cookie。
- `DELETE /api/v1/auth/sessions` 撤销本人除当前外的全部会话，返回数量。
- `POST /api/v1/auth/password` 校验当前密码后改密，并撤销其他会话。
- `PATCH /api/v1/users/{id}` 由管理员改角色或禁用/启用用户；禁用立即删除该用户全部会话。
- `DELETE /api/v1/users/{id}` 删除用户（级联删除会话）。

保护规则：不能禁用或删除当前登录账号；不能降级、禁用或删除最后一名启用的管理员；禁用用户登录返回 403（密码正确时）；被禁用用户的既有会话立即失效。全部操作写入审计（`auth.password_change`、`auth.session_revoke`、`user.update`、`user.delete`）。

登录限速改为 `login_throttle(key, failures, window_start)` 的 SQLite UPSERT：同一用户名+来源 5 次失败后窗口内返回 429，成功登录清除记录，1 小时后清理旧行。验收：5 次失败后正确密码 429，重启 `nasd` 后仍为 429（`Retry-After: 299`）。 [账户实现](../rust-nas/crates/nas-api/src/auth/mod.rs) [限速](../rust-nas/crates/nas-api/src/auth/limiter.rs) [用户接口](../rust-nas/crates/nas-api/src/users.rs) [迁移](../rust-nas/migrations/0005_accounts.sql) [验收日志](../acceptance/m2-security/account-management.log)

单元测试覆盖改密、会话列表/撤销、禁用/启用/改角色/删除、最后管理员保护与限速跨重启，nas-api 共 16 个测试。真实 HTTP 冒烟结果：改密后旧密码 401、新密码 200；撤销其他会话后旧 Cookie 401；禁用用户登录 403、删除后 401；最后管理员降级 409。

### 8.8 GPUI 登录与初始化页面（2026-12-07）

浏览器适配新增 `nas-web::platform::auth`：`GET /auth/status` 判断是否初始化，`GET /auth/me` 读取现有会话，`POST /auth/bootstrap`、`/auth/login`、`/auth/logout` 复用同源 Cookie。GPUI 增加认证状态机（检查中、首次初始化、登录、已登录、验收旁路、错误），首次初始化与登录使用独立字段实体；密码字段以 `*` 遮罩，禁用复制/剪切；字段有独立元素 ID 与隐藏定位标记，便于无障碍与浏览器验收。

键盘：用户名、密码、确认密码支持 Tab/Shift-Tab 切换，Enter 提交；登录/初始化成功与登出后清空 GPUI 字段和隐藏 textarea，避免密码残留在 DOM。概览页展示当前用户、角色与退出登录；M0 验收服务的旁路模式保持不变。

2026-12-07 Chrome 158 在空库上通过：首次初始化创建 admin 后进入概览；密码字段显示遮罩；错误密码显示“用户名或密码不正确”；登出回到登录页；Tab + Enter 完成重新登录；刷新后会话保持；390×844 移动视口无横向溢出。截图与 JSON 记录见验收目录。 [认证适配](../rust-nas/crates/nas-web/src/platform/auth.rs) [状态机](../rust-nas/crates/nas-web/src/app.rs) [验收脚本](../acceptance/m2-auth-ui/check-auth-final.ps1) [验收记录](../acceptance/m2-auth-ui/auth-final.json) [初始化截图](../acceptance/m2-auth-ui/setup.png) [登录截图](../acceptance/m2-auth-ui/login.png) [概览截图](../acceptance/m2-auth-ui/dashboard.png)

已知细节：密码遮罩随后改为按字符数渲染的圆点 `•` 并提供“显示密码/隐藏密码”开关，见 8.9。

### 8.9 任务恢复、审计保留与页面补全（2026-12-07）

后端补齐三个运行期边界：

- 任务恢复：`recover_interrupted_jobs` 在启动时把残留的 `running/queued` 任务标记为 `failed`，写入错误说明并记录 `job.recover` 审计，避免重启后出现永不结束的任务。
- 审计保留：`prune_audit_events` 按 `NASD_AUDIT_RETENTION_DAYS`（默认 90，最小 1）在启动时和每 24 小时清理过期事件，启动日志记录清理数量。
- 可信代理：`NASD_TRUSTED_PROXIES` 逗号分隔 IP；仅当直连 peer 在名单内才解析 `X-Forwarded-For`，并从右向左取第一个非可信地址，用于登录限速键、会话 `source_ip` 与审计来源。未配置时完全忽略该头。
- 写操作（初始化、登录、登出、改密、会话撤销、用户增删改、建任务）统一经 `ApiState::client_ip` 解析真实来源。

前端新增 `platform/{http,jobs,account,admin}.rs` 与任务、账户、用户、审计四个页面；`EventSource` 单连接在 `open` 时重新拉取任务列表，实现断线重连后的状态补齐；密码字段改为按字符数渲染的 `•` 遮罩并提供“显示密码”开关，字段级 `aria-label`（用户名/密码/确认密码）随焦点更新。

字形约束：内置字体为 IBM Plex Sans 与 Noto Sans SC 子集，两者都不含 U+25CF（●）。早期遮罩 `●` 在 Canvas 中渲染成空心方框，已改用两者都覆盖的 U+2022（•）。新增符号前必须先确认随包字体覆盖该码位。

验收（Chrome 158.0.8127.108，CDP 驱动，1280×800 窗口）：空库初始化创建 admin，三个字段标签正确，密码显隐切换生效；导航 7 项；`database.optimize` 任务经 SSE 从排队跑到 succeeded（进度 100）；用 `Network.emulateNetworkConditions` 断网后 SSE 自动重连（收到 `open`）；改密后其他会话被撤销，会话列表 1 条且 `source_ip` 为真实客户端 `192.168.8.189`；用户页 `admin:admin:False`；审计含 `auth.password_change,job.create,auth.bootstrap`；用新密码重新登录成功。nas-api 单测 20 个全过，workspace Clippy 干净，wasm32 检查与 Trunk release 构建通过。 [任务恢复](../rust-nas/crates/nas-api/src/jobs.rs) [审计保留](../rust-nas/crates/nas-api/src/audit.rs) [可信代理](../rust-nas/crates/nas-api/src/lib.rs) [验收结果](../acceptance/m2-ui-20261207/final/result.json) [初始化截图](../acceptance/m2-ui-20261207/final/setup-password-masked.png) [任务截图](../acceptance/m2-ui-20261207/final/tasks.png) [账户截图](../acceptance/m2-ui-20261207/final/account.png) [用户截图](../acceptance/m2-ui-20261207/final/users.png) [审计截图](../acceptance/m2-ui-20261207/final/audit.png)

### 8.10 行内无障碍按钮与无头验收（2026-12-07）

补齐上一轮列出的三项页面缺口与一项后端边界：

- 行内原生按钮：`platform::set_row_actions` 按“键 → 标签 → 事件”在 `#nas-row-actions` 容器里创建真实 `<button class="nas-row-action">`，`platform::position_row_action` 把 Canvas 里绘制的按钮矩形同步成按钮的 `position: fixed` 几何；点击或键盘 Enter 都通过同一条 `PlatformEvent::RowAction(RowActionKind)` 通道回到 `Prototype::apply_row_action`。键使用稳定标识（任务 `job.id`、会话 `session.id`、用户 `username`），避免行序变化导致错点。
- 用户创建表单：管理员页新增 `nas-box-users-username` / `nas-box-users-password` 两个标记输入框与“角色/创建用户”按钮，默认角色为普通用户，创建成功后清空输入并刷新列表。
- 审计手动清理：`POST /api/v1/audit/prune`（`PruneAuditRequest{before}`）删除指定时间点之前或全部事件，写 `audit.prune` 审计并返回删除条数；页面上由“清理全部审计记录”按钮触发。
- 可信代理 CIDR：`NASD_TRUSTED_PROXIES` 升级为 `ipnet::IpNet`，既接受裸 IP 也接受 `10.0.0.0/24` 形式，裸 IP 在解析失败后回退为 `/32`。

两处回归由验收暴露并修复：`render_tasks` 末尾误把构建好的页面树丢弃成空 `div`（任务页正文空白）；`sync_accessible_page` 的 `has_text_field` 只包含账户页，导致用户页的隐藏 IME 被 `hidden` 隐藏、字段无法获得焦点。行内按钮在纵向卡片里还会被拉伸到整行宽度（692px），改为包一层 `div().flex()` 后恢复内容宽度（88px）。

验收（Chrome 158.0.8127.108，`--headless=new` 无头模式，CDP 驱动，1280×800）：空库初始化 → 登录 → `database.optimize` 经 SSE 到 succeeded → 断网重连 `open` → 页面内二次登录后账户页用键盘 Enter 撤销会话（2 → 1，焦点轮廓 solid）→ 表单创建 `tester1`（普通用户）→ 行内禁用/启用 → 行内角色 `user → readonly` → 行内删除（先取消再确认）→ 审计页来源 IP 均为 `192.168.8.189` → 手动清理 20 → 1 条并提示“已清理 N 条审计记录。”→ 改密后用新密码重新登录。取消任务按钮因 `PRAGMA optimize` 毫秒级完成，改用预置 `queued` 任务确定性验证：按钮 88×34、Enter 激活后 `queued → cancelled`。nas-api 21 个单测全过，workspace Clippy 干净，wasm32 检查与 Trunk release 构建通过。 [无头验收结果](../acceptance/m3-ui-20261207/headless-full/result.json) [取消任务证据](../acceptance/m3-ui-20261207/job-cancel/result.json) [用户页截图](../acceptance/m3-ui-20261207/headless-full/users.png) [审计清理截图](../acceptance/m3-ui-20261207/headless-full/audit-after-prune.png)

## 9. 质量检查

后端和共享 crate：

``` bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

WASM 前端：

-   检查 wasm32 target 编译。
-   检查 release 构建。
-   在实际目标浏览器验证 GPU 初始化和渲染。
-   验证中文字体、IME、键盘、触控和文件上传下载。
-   检查浏览器控制台和网络请求错误。

如果环境缺失导致检查无法运行，必须如实报告，不得声称通过。

## 10. 仪表盘与系统监控（M3）

`GET /api/v1/system/metrics` 返回单次快照，`GET /api/v1/system/metrics/events` 为 SSE，逐次发送 `metrics` 完整快照，采样失败时发送 `metrics-unavailable`。两条路由复用会话鉴权，匿名返回 401，指标 SSE 每次推送前重新校验会话。降级的局部指标以 `null` 或不可用状态表示。关闭服务时主动结束指标和任务 SSE。

- CPU、内存、负载、主机名、Linux 内核和运行时间来自 `/proc`。CPU 整机使用率按约 250 毫秒窗口内的累计差分计算。内存已用量取 `MemTotal - MemAvailable`。
- 容量由 `/proc/self/mountinfo` 与 `statvfs` 获取，只展示本地块设备挂载，区分已用与可供普通用户使用的空间。磁盘 I/O 按 `/proc/diskstats` 的 512 字节扇区计数差分，展示整设备速率，排除分区和 loop、ram、zram 设备。NAS 实测根分区为 Btrfs，`/data` 为 XFS，概览按实际文件系统展示。
- 非回环网卡的状态来自 `/sys/class/net`，收发吞吐按 `/proc/net/dev` 的字节计数差分。磁盘和网络速率是同一短采样窗口内的平均值，计数回退或缺少基线时不展示数值。
- 温度优先读取 hwmon，找不到有效 hwmon 读数时回退到 thermal zone。内核毫摄氏度转换为摄氏度。无可读传感器时给出空态。
- 关键服务通过已有 `nas-privd` 只读接口查询固定的 `nasd.service`、`nas-privd.service`、`systemd-networkd.service`、`sshd.service` 和 `smb.service`，状态缓存 30 秒，特权助手不可达时不影响其他指标。

`NASD_METRICS_INTERVAL_SECONDS` 接受 2 到 60 秒，默认 5 秒。普通请求和 SSE 复用同一缓存，文件采集放在阻塞线程，活跃连接按需采样。概览首次进入拉取快照，浏览器自动重连后由服务端立即发送完整快照，离开概览或登出时关闭指标连接。CPU 和内存图各保留最近 30 个样本。刷新按钮支持鼠标、键盘与触控，屏幕阅读器可以查看最新文本摘要，自动更新不会反复打断播报。

2026-12-08，`mise run check` 和 `mise run release` 通过。在 NAS 临时实例核对磁盘、网卡、7 个温度读数与服务状态；在 Windows 无头 Chrome 158 验证桌面及 390 CSS 像素布局、键盘和触摸刷新、主动重启服务后的原页面重连，以及离开概览释放 SSE。中文 IME 与同源文件传输回归通过。正式服务部署待授权。 [验收报告](../acceptance/m3-final-20261208/ACCEPTANCE.md) [完整构建摘要](../acceptance/m3-final-20261208/release.sha256)

## 12. 文件中心（M4）

`nas-files` 负责共享根目录内的全部文件操作。所有请求路径都是相对根目录的字符串，解析时拒绝 `.`、`..`、空段与内部保留目录，并逐级 `lstat` 拒绝任何符号链接，因此无法借链接逃逸根目录。根目录在启动时 canonicalize，配置错误会直接导致 `nasd` 启动失败。

| 能力 | 实现 |
| --- | --- |
| 浏览 | `GET /api/v1/files`，按名称/大小/时间排序，每页最多 200 项，默认 100。 |
| 预览 | `GET /api/v1/files/preview`，文本最多读取 64 KiB，二进制返回说明。 |
| 下载 | `GET /api/v1/files/download`，`ReaderStream` 流式输出，不整体读取。 |
| 变更 | `POST /files` 建目录、`/files/rename`、`/files/move`、`/files/copy`、`DELETE /files` 入回收站。 |
| 回收站 | `GET /files/trash`、`POST /files/trash/restore`、`DELETE /files/trash/{id}`；条目位于根目录 `.nas-trash`，元数据记录原路径。 |
| 上传 | `POST /files/uploads` 建立会话，`PUT /files/uploads/{id}?offset=` 追加 4 MiB 分片，`POST .../commit` 刷盘后原子重命名，`DELETE` 取消。 |

写操作拒绝只读账号并记录审计（`file.mkdir/rename/move/copy/trash/restore/purge/upload*`）。临时文件位于根目录 `.nas-uploads`，与目标同一文件系统，保证提交时可原子重命名；取消或失败会删除临时文件，提交前目标路径不可见。

2026-12-08 验收：64 MiB 分片上传期间 `nasd` 常驻内存零增长（29532→29536 KiB），提交后 SHA-256 一致且无临时残留；偏移错位返回 409；路径逃逸与符号链接返回 422；只读账号 403；回收站删除/恢复、重命名/复制/移动、文本预览与下载校验通过。无头 Chrome 验证文件页列表、目录进入、预览播报与 390 CSS 像素布局。 [验收报告](../acceptance/m4-20261208/ACCEPTANCE.md) [HTTP 记录](../acceptance/m4-20261208/http-result.json)

已知缺口：自动化脚本无法激活工具栏“新建目录/重命名/上传/删除”行内按钮（行内“预览/选择”可正常触发），这些操作已由 HTTP 端到端覆盖，浏览器按钮激活待人工确认。正式服务未安装本次 release，部署待授权。
