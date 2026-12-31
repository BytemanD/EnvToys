//! 应用偏好（主题模式、强调配色）持久化与主题应用。
//!
//! 偏好落到统一 SQLite（`app_prefs` 表）；主题模式取值为 `system | light | dark`，
//! 默认 `system`。Kit 的 `ThemeMode` 只有 Light/Dark：跟随系统时由
//! `Theme::sync_system_appearance()` 解析，显式选择深色/浅色时用 `Theme::change`。

use std::path::PathBuf;

use gpui_kit::{Hsla, rgb};
use gpui_kit::component::theme::Theme;

use crate::core::db::AppDatabase;

/// 主题模式偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefThemeMode {
    /// 跟随系统外观。
    System,
    Light,
    Dark,
}

impl Default for PrefThemeMode {
    fn default() -> Self {
        Self::System
    }
}

impl PrefThemeMode {
    /// 持久化存储值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// 界面展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// 全部可选项（值, 展示名）。
    pub fn options() -> [(&'static str, &'static str); 3] {
        [
            ("system", "跟随系统"),
            ("light", "浅色"),
            ("dark", "深色"),
        ]
    }

    /// 快捷切换顺序：跟随系统 → 浅色 → 深色 → 跟随系统。
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

/// 一组强调配色。颜色以 hex 保存，应用主题时再转为 `Hsla`（`rgb` 不是 const fn）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPalette {
    pub id: &'static str,
    pub name: &'static str,
    pub accent_hex: u32,
    pub hover_hex: u32,
}

impl AccentPalette {
    /// 主强调色。
    pub fn accent_color(&self) -> Hsla {
        rgb(self.accent_hex).into()
    }

    /// 悬停/按下强调色。
    pub fn hover_color(&self) -> Hsla {
        rgb(self.hover_hex).into()
    }
}

/// 内置配色组；首项为默认 Iris 鸢尾紫。
pub static ACCENT_PALETTES: &[AccentPalette] = &[
    AccentPalette {
        id: "iris",
        name: "鸢尾紫",
        accent_hex: 0x7C6CFF,
        hover_hex: 0x8D7EFF,
    },
    AccentPalette {
        id: "ocean",
        name: "海蓝",
        accent_hex: 0x3B82F6,
        hover_hex: 0x60A5FA,
    },
    AccentPalette {
        id: "emerald",
        name: "松绿",
        accent_hex: 0x30A46C,
        hover_hex: 0x3FB87D,
    },
    AccentPalette {
        id: "amber",
        name: "琥珀",
        accent_hex: 0xF5A623,
        hover_hex: 0xFFB84D,
    },
    AccentPalette {
        id: "rose",
        name: "绛红",
        accent_hex: 0xE5484D,
        hover_hex: 0xF26D71,
    },
];

/// 按 id 取配色；未知 id 回退到默认 Iris。
pub fn accent_palette(id: &str) -> &'static AccentPalette {
    ACCENT_PALETTES
        .iter()
        .find(|palette| palette.id == id)
        .unwrap_or(&ACCENT_PALETTES[0])
}

/// 用配色组覆盖主题中的强调色板（accent / primary / ring / link / 主按钮等）。
pub fn apply_accent(theme: &mut Theme, palette: &AccentPalette) {
    let white = rgb(0xFFFFFF).into();
    let accent = palette.accent_color();
    let hover = palette.hover_color();
    theme.colors.accent = accent;
    theme.colors.accent_foreground = white;
    theme.colors.primary = accent;
    theme.colors.primary_foreground = white;
    theme.colors.primary_hover = hover;
    theme.colors.primary_active = hover;
    theme.colors.ring = accent;
    theme.colors.link = accent;
    theme.colors.button_primary = accent;
    theme.colors.button_primary_foreground = white;
    theme.colors.button_primary_hover = hover;
    theme.colors.button_primary_active = hover;
    // 侧栏选中项单独取这组颜色，不跟随 accent；同步后选中态与悬停态才和强调色一致。
    theme.colors.sidebar_accent = accent.alpha(0.8);
    theme.colors.sidebar_accent_foreground = white;
}

/// 偏好持久化存储（SQLite `app_prefs` 表）。
#[derive(Debug, Clone)]
pub struct PreferencesStore {
    db: AppDatabase,
}

impl PreferencesStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn theme_mode(&self) -> PrefThemeMode {
        self.db
            .pref_get("theme_mode")
            .map(|value| PrefThemeMode::from_str(&value))
            .unwrap_or_default()
    }

    pub fn set_theme_mode(&self, mode: PrefThemeMode) {
        let _ = self.db.pref_set("theme_mode", mode.as_str());
    }

    pub fn accent_id(&self) -> String {
        self.db
            .pref_get("accent_id")
            .unwrap_or_else(|| ACCENT_PALETTES[0].id.to_string())
    }

    pub fn set_accent_id(&self, id: &str) {
        let _ = self.db.pref_set("accent_id", id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-prefs-store-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn theme_mode_roundtrip_and_default() {
        assert_eq!(PrefThemeMode::default(), PrefThemeMode::System);
        assert_eq!(PrefThemeMode::from_str("light"), PrefThemeMode::Light);
        assert_eq!(PrefThemeMode::from_str("dark"), PrefThemeMode::Dark);
        assert_eq!(PrefThemeMode::from_str("system"), PrefThemeMode::System);
        assert_eq!(PrefThemeMode::from_str(""), PrefThemeMode::System);
        for mode in [
            PrefThemeMode::System,
            PrefThemeMode::Light,
            PrefThemeMode::Dark,
        ] {
            assert_eq!(PrefThemeMode::from_str(mode.as_str()), mode);
        }
    }

    #[test]
    fn theme_mode_cycles_through_all_states() {
        assert_eq!(PrefThemeMode::System.next(), PrefThemeMode::Light);
        assert_eq!(PrefThemeMode::Light.next(), PrefThemeMode::Dark);
        assert_eq!(PrefThemeMode::Dark.next(), PrefThemeMode::System);
    }

    #[test]
    fn accent_lookup_falls_back_to_default() {
        assert_eq!(accent_palette("iris").id, "iris");
        assert_eq!(accent_palette("unknown").id, "iris");
        assert_eq!(ACCENT_PALETTES[0].id, "iris");
    }

    #[test]
    fn preferences_store_persists_mode_and_accent() {
        let dir = temp_dir("store");
        let store = PreferencesStore::new(dir.join("envtoys.db"));
        assert_eq!(store.theme_mode(), PrefThemeMode::System);
        assert_eq!(store.accent_id(), "iris");

        store.set_theme_mode(PrefThemeMode::Dark);
        store.set_accent_id("ocean");
        assert_eq!(store.theme_mode(), PrefThemeMode::Dark);
        assert_eq!(store.accent_id(), "ocean");

        let reopened = PreferencesStore::new(dir.join("envtoys.db"));
        assert_eq!(reopened.theme_mode(), PrefThemeMode::Dark);
        assert_eq!(reopened.accent_id(), "ocean");
        let _ = fs::remove_dir_all(&dir);
    }
}
