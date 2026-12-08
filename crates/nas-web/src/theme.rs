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
    pub panel: u32,
    pub subtle: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub accent_soft: u32,
    pub accent_soft_border: u32,
    pub success: u32,
    pub danger: u32,
    pub warning: u32,
    pub warning_soft: u32,
    pub danger_soft: u32,
}

pub const LIGHT: Palette = Palette {
    bg: 0xf5f7fa,
    panel: 0xffffff,
    subtle: 0xf4f6fa,
    border: 0xdce3ed,
    border_strong: 0x8693a4,
    text: 0x192230,
    muted: 0x5b6675,
    accent: 0x2f6fed,
    accent_text: 0xffffff,
    accent_soft: 0xdbe6ff,
    accent_soft_border: 0x9eb4d8,
    success: 0x216047,
    danger: 0x8d3b29,
    warning: 0x8a6a1f,
    warning_soft: 0xfff7e0,
    danger_soft: 0xf6d9d3,
};

pub const DARK: Palette = Palette {
    bg: 0x0e1117,
    panel: 0x171b23,
    subtle: 0x1f242e,
    border: 0x2b3240,
    border_strong: 0x465063,
    text: 0xe8edf5,
    muted: 0xa3aec0,
    accent: 0x7fa4ff,
    accent_text: 0x0b1020,
    accent_soft: 0x22304d,
    accent_soft_border: 0x3b5483,
    success: 0x74d3a0,
    danger: 0xff9b86,
    warning: 0xf0c66b,
    warning_soft: 0x332c1c,
    danger_soft: 0x3a2420,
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
