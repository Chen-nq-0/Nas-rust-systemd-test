//! 设计令牌、主题与动效偏好。
//!
//! 单 Canvas 应用使用统一的颜色、间距、圆角和动效令牌；主题支持浅色、深色与
//! 跟随系统，动效支持减少与跟随系统。设置保存在浏览器 localStorage，只影响 UI，
//! 不进入 NAS 配置数据库。

use std::{cell::RefCell, time::Duration};

use crate::platform;

#[allow(dead_code)]
pub const SPACE_1: f32 = 4.;
#[allow(dead_code)]
pub const SPACE_2: f32 = 8.;
#[allow(dead_code)]
pub const SPACE_3: f32 = 12.;
#[allow(dead_code)]
pub const SPACE_4: f32 = 16.;
#[allow(dead_code)]
pub const RADIUS_SM: f32 = 4.;
#[allow(dead_code)]
pub const RADIUS_MD: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "深色（默认）",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    /// 主题只有两态：深色（默认）与浅色。
    ///
    /// `System` 是旧版本遗留值（localStorage 里可能是 "system"），
    /// 现按深色处理，并在切换时归一化掉，不再进入循环。
    fn next(self) -> Self {
        match self {
            Self::System | Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "dark",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionMode {
    System,
    Reduce,
    Allow,
}

impl MotionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Reduce => "减少动效",
            Self::Allow => "允许动效",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::System => Self::Reduce,
            Self::Reduce => Self::Allow,
            Self::Allow => Self::System,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Reduce => "reduce",
            Self::Allow => "allow",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "reduce" => Self::Reduce,
            "allow" => Self::Allow,
            _ => Self::System,
        }
    }
}

// ───────────────────────── UI v3「深色霓虹科技感」令牌 ─────────────────────────
//
// 与上面的 macOS 调色板并存：v3 面向深色霓虹方向，浅色作为备选。
// 设计稿参考 `mockup-v3.html`，落地时按 GPUI Web 的实际能力做了三处调整：
//
// 1. 面板改为**高不透明度实色**（原 v3 稿用 `backdrop-filter` 模糊，GPUI Web 的
//    `background_appearance()` 恒返回 `Opaque`，无 backdrop 通道，做不到）。
// 2. 按钮与 Logo 的渐变**降为两色**：GPUI 的 `Background.colors` 是
//    `[LinearColorStop; 2]`，写死两个色标。三色只在 1px 装饰线上用 canvas 分段绘制。
// 3. 标题**不做渐变文字、不加发光**：`TextRun.color` 是单色且无 text-clip，
//    全 gpui 树也没有 `text_shadow`；`box_shadow` 只按元素矩形模糊，不跟随字形。

/// v3 霓虹三原色：青 → 蓝 → 紫。
pub const NEON_CYAN: u32 = 0x22d3ee;
pub const NEON_BLUE: u32 = 0x3b82f6;
pub const NEON_VIOLET: u32 = 0xa78bfa;

/// v3 语义色。
pub const NEON_GREEN: u32 = 0x34d399;
pub const NEON_AMBER: u32 = 0xfbbf24;
pub const NEON_RED: u32 = 0xf87171;
/// 断开/禁用状态用的低饱和红：不比 UP 的绿色更抢眼。
pub const NEON_RED_DIM: u32 = 0xb45454;

/// 4px 栅格间距。
#[allow(dead_code)]
pub const V3_SPACE_1: f32 = 4.;
#[allow(dead_code)]
pub const V3_SPACE_2: f32 = 8.;
#[allow(dead_code)]
pub const V3_SPACE_3: f32 = 12.;
#[allow(dead_code)]
pub const V3_SPACE_4: f32 = 16.;
#[allow(dead_code)]
pub const V3_SPACE_5: f32 = 20.;
#[allow(dead_code)]
pub const V3_SPACE_6: f32 = 24.;
#[allow(dead_code)]
pub const V3_SPACE_8: f32 = 32.;

/// 圆角阶梯 4 / 6 / 8 / 11 / 14。
#[allow(dead_code)]
pub const V3_RADIUS_XS: f32 = 4.;
pub const V3_RADIUS_SM: f32 = 6.;
pub const V3_RADIUS_MD: f32 = 8.;
pub const V3_RADIUS_LG: f32 = 11.;
pub const V3_RADIUS_XL: f32 = 14.;

/// 字号阶梯 10 / 11 / 12 / 13 / 14 / 17 / 20 / 26 / 32。
#[allow(dead_code)]
pub const V3_FS_10: f32 = 10.;
pub const V3_FS_11: f32 = 11.;
pub const V3_FS_12: f32 = 12.;
pub const V3_FS_13: f32 = 13.;
pub const V3_FS_14: f32 = 14.;
pub const V3_FS_17: f32 = 17.;
#[allow(dead_code)]
pub const V3_FS_20: f32 = 20.;
pub const V3_FS_26: f32 = 26.;
#[allow(dead_code)]
pub const V3_FS_32: f32 = 32.;

/// 背景网格线间距（px）。
pub const V3_GRID: f32 = 44.;

/// v3 调色板。深色为主，浅色作为备选。
///
/// 部分字段在后续页面铺开时启用。
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct V3Palette {
    /// 近黑底。
    pub bg: u32,
    /// 面板底（高不透明度实色，替代 v3 稿的毛玻璃）。
    pub surface: u32,
    /// 登录卡/弹窗底，比面板略亮一档形成层次。
    pub surface_2: u32,
    /// 输入框等下沉区。
    pub sunken: u32,
    /// 细边框。
    pub hair: u32,
    /// 强边框 / 高光线。
    pub hair_2: u32,
    /// 网格线颜色（不透明；由绘制时统一降 alpha）。
    pub grid: u32,
    /// 输入框未聚焦边框（白色 8% / 深色 8%，0xRRGGBBAA）。
    pub field_border: u32,
    /// 主文字。
    pub t1: u32,
    /// 次文字。
    pub t2: u32,
    /// 弱文字 / 标签。
    pub t3: u32,
    /// 长串标识符（UUID / 序列号 / 通电时间）专用，比 t3 再亮一档。
    pub ident: u32,
    /// 细元素凹槽底色（进度条轨道、骨架屏、折线槽、滚动条槽）。
    ///
    /// **不要用 `sunken`**：sunken(#0B0E15) 比面板(#0F121B) 还暗，
    /// 每通道只差 4–6，人眼在深色屏上无法辨识「这里有个元素」。
    /// 本值取 #263041（用户指定死值），与面板差 ≥ 15。
    pub track: u32,
    /// 弹窗遮罩（纯半透明黑，不用 backdrop-filter）。
    pub scrim: u32,
    /// 主强调色（青）。
    pub accent: u32,
    /// 状态色。
    pub green: u32,
    pub amber: u32,
    pub red: u32,
    pub violet: u32,
    /// 状态胶囊底色（已含低透明度）。
    pub green_dim: u32,
    pub cyan_dim: u32,
    pub violet_dim: u32,
    pub amber_dim: u32,
    pub red_dim: u32,
}

/// v3 深色（默认）。
pub const V3_DARK: V3Palette = V3Palette {
    bg: 0x05060a,
    surface: 0x0f121b,
    surface_2: 0x131722,
    sunken: 0x0b0e15,
    hair: 0x1e2330,
    hair_2: 0x2f3646,
    grid: 0x0d0f16,
    field_border: 0xffffff14,
    t1: 0xe8edf5,
    t2: 0x9aa5b6,
    t3: 0x8b96a8,
    ident: 0x8b96a8,
    track: 0x263041,
    scrim: 0x020408c7,
    accent: NEON_CYAN,
    green: NEON_GREEN,
    amber: NEON_AMBER,
    red: NEON_RED,
    violet: NEON_VIOLET,
    green_dim: 0x34d39924,
    cyan_dim: 0x22d3ee24,
    violet_dim: 0xa78bfa24,
    amber_dim: 0xfbbf2424,
    red_dim: 0xf8717124,
};

/// v3 浅色（备选）。面板按决策用实色 `#FFFFFF`。
pub const V3_LIGHT: V3Palette = V3Palette {
    bg: 0xf4f6fa,
    surface: 0xffffff,
    surface_2: 0xffffff,
    sunken: 0xf1f4f9,
    hair: 0xdde3ee,
    hair_2: 0xb9c3d4,
    grid: 0x0a0f172a,
    field_border: 0x0f172a14,
    t1: 0x0f172a,
    t2: 0x52627a,
    t3: 0x8494ac,
    ident: 0x6b7a94,
    track: 0xe6ebf3,
    scrim: 0x0f172ac6,
    accent: 0x0891b2,
    green: 0x059669,
    amber: 0xd97706,
    red: 0xdc2626,
    violet: 0x7c3aed,
    green_dim: 0x0596691c,
    cyan_dim: 0x0891b21c,
    violet_dim: 0x7c3aed1c,
    amber_dim: 0xd977061e,
    red_dim: 0xdc26261c,
};

/// 返回当前主题的 v3 调色板。
pub fn v3() -> &'static V3Palette {
    if dark() { &V3_DARK } else { &V3_LIGHT }
}

/// 统一的颜色令牌。新增颜色必须先进入本结构，避免页面散落硬编码。
///
/// 部分字段在 v3 改造后暂未被读取，保留以便其它页面回退或继续使用。
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub field: u32,
    pub sidebar: u32,
    pub sidebar_highlight: u32,
    pub panel: u32,
    pub subtle: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub accent_hover: u32,
    pub accent_soft: u32,
    pub accent_soft_border: u32,
    pub success: u32,
    pub danger: u32,
    pub warning: u32,
    pub warning_soft: u32,
    pub danger_soft: u32,
}

/// 旧 macOS 调色板（遗留）。v3 起全部页面改用 `V3_DARK`/`V3_LIGHT`，
/// 这里保留定义仅为将来可能的「经典主题」选项，不再被读取。
#[allow(dead_code)]
pub const LIGHT: Palette = Palette {
    bg: 0xf6f5f3,
    field: 0xefeff2,
    sidebar: 0xf9f8f6,
    sidebar_highlight: 0xffffff,
    panel: 0xffffff,
    subtle: 0xf2f2f7,
    border: 0xe8e8ed,
    border_strong: 0xc7c7cc,
    text: 0x1d1d1f,
    muted: 0x86868b,
    accent: 0x007aff,
    accent_text: 0xffffff,
    accent_hover: 0x0062cc,
    accent_soft: 0xd6e8ff,
    accent_soft_border: 0x99c9ff,
    success: 0x34c759,
    danger: 0xff3b30,
    warning: 0xff9f0a,
    warning_soft: 0xfff4e5,
    danger_soft: 0xffe5e3,
};

#[allow(dead_code)]
pub const DARK: Palette = Palette {
    bg: 0x1c1c1e,
    field: 0x3a3a3c,
    sidebar: 0x232325,
    sidebar_highlight: 0x3a3a3c,
    panel: 0x2c2c2e,
    subtle: 0x3a3a3c,
    border: 0x38383a,
    border_strong: 0x545458,
    text: 0xf5f5f7,
    muted: 0x98989d,
    accent: 0x0a84ff,
    accent_text: 0xffffff,
    accent_hover: 0x409cff,
    accent_soft: 0x0a2540,
    accent_soft_border: 0x1c4f80,
    success: 0x30d158,
    danger: 0xff453a,
    warning: 0xffd60a,
    warning_soft: 0x3a2e1a,
    danger_soft: 0x3a2220,
};

#[derive(Clone, Copy)]
struct Settings {
    mode: ThemeMode,
    motion: MotionMode,
    system_reduce: bool,
}

thread_local! {
    static SETTINGS: RefCell<Settings> = const {
        RefCell::new(Settings {
            mode: ThemeMode::Dark,
            motion: MotionMode::System,
            system_reduce: false,
        })
    };
}

/// 从 localStorage 与系统偏好初始化；页面启动时调用一次。
pub fn init() {
    let system_reduce = platform::prefers_reduced_motion();
    let mode = platform::storage_get("nas-theme")
        .map(|value| ThemeMode::parse(&value))
        .unwrap_or(ThemeMode::Dark);
    let motion = platform::storage_get("nas-motion")
        .map(|value| MotionMode::parse(&value))
        .unwrap_or(MotionMode::System);
    SETTINGS.with(|settings| {
        *settings.borrow_mut() = Settings {
            mode,
            motion,
            system_reduce,
        };
    });
}

pub fn mode() -> ThemeMode {
    SETTINGS.with(|settings| settings.borrow().mode)
}

pub fn motion() -> MotionMode {
    SETTINGS.with(|settings| settings.borrow().motion)
}

pub fn cycle_mode() -> ThemeMode {
    let next = mode().next();
    SETTINGS.with(|settings| settings.borrow_mut().mode = next);
    platform::storage_set("nas-theme", next.key());
    next
}

pub fn cycle_motion() -> MotionMode {
    let next = motion().next();
    SETTINGS.with(|settings| settings.borrow_mut().motion = next);
    platform::storage_set("nas-motion", next.key());
    next
}

pub fn dark() -> bool {
    SETTINGS.with(|settings| {
        let settings = settings.borrow();
        match settings.mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            // v3 以深色为主、浅色为备选：`System` 一律按深色处理，
            // 系统为浅色时也不自动切浅色（避免用户首次打开看到削弱版观感）。
            // 想用浅色请在设置里显式切到「浅色」。
            ThemeMode::System => true,
        }
    })
}

pub fn reduced_motion() -> bool {
    SETTINGS.with(|settings| {
        let settings = settings.borrow();
        match settings.motion {
            MotionMode::Reduce => true,
            MotionMode::Allow => false,
            MotionMode::System => settings.system_reduce,
        }
    })
}

/// 返回当前主题的颜色令牌。
#[allow(dead_code)]
pub fn palette() -> &'static Palette {
    if dark() { &DARK } else { &LIGHT }
}

/// 动效时长；减少动效时返回 0，由调用方直接落到终态。
pub fn motion_duration(base_ms: u64) -> Duration {
    if reduced_motion() {
        Duration::from_millis(0)
    } else {
        Duration::from_millis(base_ms.min(240))
    }
}
