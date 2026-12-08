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
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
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

/// 统一的颜色令牌。新增颜色必须先进入本结构，避免页面散落硬编码。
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
    system_dark: bool,
    system_reduce: bool,
}

thread_local! {
    static SETTINGS: RefCell<Settings> = const {
        RefCell::new(Settings {
            mode: ThemeMode::System,
            motion: MotionMode::System,
            system_dark: false,
            system_reduce: false,
        })
    };
}

/// 从 localStorage 与系统偏好初始化；页面启动时调用一次。
pub fn init() {
    let system_dark = platform::prefers_dark();
    let system_reduce = platform::prefers_reduced_motion();
    let mode = platform::storage_get("nas-theme")
        .map(|value| ThemeMode::parse(&value))
        .unwrap_or(ThemeMode::System);
    let motion = platform::storage_get("nas-motion")
        .map(|value| MotionMode::parse(&value))
        .unwrap_or(MotionMode::System);
    SETTINGS.with(|settings| {
        *settings.borrow_mut() = Settings {
            mode,
            motion,
            system_dark,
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
            ThemeMode::System => settings.system_dark,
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
