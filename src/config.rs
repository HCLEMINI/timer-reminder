use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const APP_DIR_NAME: &str = "RustTimerReminder";
pub const CONFIG_FILE_NAME: &str = "config.json";
pub const DEFAULT_MESSAGE: &str = "该休息一下了，起来活动活动吧！";
pub const MAX_MESSAGE_CHARS: usize = 200;
pub const MAX_HOURS: u32 = 99;
pub const MAX_MINUTES: u32 = 59;
pub const MAX_SECONDS: u32 = 59;

/// 用户设置，保存在 `%APPDATA%\RustTimerReminder\config.json`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hours: u32,
    pub minutes: u32,
    pub seconds: u32,
    pub message: String,
    pub sound: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hours: 0,
            minutes: 5,
            seconds: 0,
            message: DEFAULT_MESSAGE.to_owned(),
            sound: true,
        }
    }
}

impl Config {
    /// 把从磁盘读到的值限制在合法范围内。
    pub fn normalize_loaded(&mut self) {
        self.hours = self.hours.min(MAX_HOURS);
        self.minutes = self.minutes.min(MAX_MINUTES);
        self.seconds = self.seconds.min(MAX_SECONDS);
        if self.message.trim().is_empty() {
            self.message = DEFAULT_MESSAGE.to_owned();
        }
        truncate_chars(&mut self.message, MAX_MESSAGE_CHARS);
    }

    /// 当前配置对应的周期。
    pub fn duration(&self) -> Duration {
        Duration::from_secs(self.total_seconds())
    }

    pub fn total_seconds(&self) -> u64 {
        u64::from(self.hours) * 3600 + u64::from(self.minutes) * 60 + u64::from(self.seconds)
    }

    /// 是否可以开始计时：周期至少 1 秒，且提醒内容非空。
    pub fn is_valid(&self) -> bool {
        self.total_seconds() >= 1 && !self.message.trim().is_empty()
    }

    /// 设置某个预设周期（秒）。
    #[cfg(test)]
    pub fn set_from_seconds(&mut self, total: u64) {
        let total = total.min(u64::from(MAX_HOURS) * 3600 + 59 * 60 + 59);
        self.hours = (total / 3600) as u32;
        self.minutes = ((total % 3600) / 60) as u32;
        self.seconds = (total % 60) as u32;
    }

    pub fn period_label(&self) -> String {
        period_label(self.total_seconds())
    }

    /// 读取配置；文件不存在或格式损坏时回退到默认配置。
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        Self::load_from(&path).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let mut cfg: Self = serde_json::from_str(&text).ok()?;
        cfg.normalize_loaded();
        Some(cfg)
    }

    /// 保存配置；失败时静默忽略，不影响计时主流程。
    pub fn save(&self) {
        let Some(path) = config_path() else {
            return;
        };
        let _ = self.save_to(&path);
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, json)
    }
}

/// 配置文件路径。`TIMER_REMINDER_CONFIG_DIR` 可用于覆盖默认目录（便携使用或测试）。
pub fn config_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("TIMER_REMINDER_CONFIG_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join(CONFIG_FILE_NAME));
        }
    }

    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from));

    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

    base.map(|dir| dir.join(APP_DIR_NAME).join(CONFIG_FILE_NAME))
}

/// 把秒数格式化为中文周期说明，例如 `1 小时 30 分钟`、`25 分钟`、`45 秒`。
pub fn period_label(total_seconds: u64) -> String {
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;

    let mut parts = Vec::with_capacity(3);
    if hours > 0 {
        parts.push(format!("{hours} 小时"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes} 分钟"));
    }
    if seconds > 0 {
        parts.push(format!("{seconds} 秒"));
    }
    if parts.is_empty() {
        "0 秒".to_owned()
    } else {
        parts.join(" ")
    }
}

/// 把秒数格式化为计时器表盘文字。
pub fn format_clock(total_seconds: u64, with_hours: bool) -> String {
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if with_hours {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub fn truncate_chars(text: &mut String, max_chars: usize) -> bool {
    if let Some((byte_index, _)) = text.char_indices().nth(max_chars) {
        text.truncate(byte_index);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = Config::default();
        assert!(cfg.is_valid());
        assert_eq!(cfg.total_seconds(), 300);
        assert_eq!(cfg.period_label(), "5 分钟");
    }

    #[test]
    fn empty_message_or_zero_period_is_invalid() {
        let mut cfg = Config::default();
        cfg.hours = 0;
        cfg.minutes = 0;
        cfg.seconds = 0;
        assert!(!cfg.is_valid());

        cfg.seconds = 1;
        cfg.message = "   \n\t ".to_owned();
        assert!(!cfg.is_valid());
    }

    #[test]
    fn loaded_values_are_clamped() {
        let mut cfg = Config {
            hours: 1000,
            minutes: 99,
            seconds: 120,
            message: "x".repeat(MAX_MESSAGE_CHARS + 50),
            sound: false,
        };
        cfg.normalize_loaded();
        assert_eq!(cfg.hours, MAX_HOURS);
        assert_eq!(cfg.minutes, MAX_MINUTES);
        assert_eq!(cfg.seconds, MAX_SECONDS);
        assert_eq!(cfg.message.chars().count(), MAX_MESSAGE_CHARS);
    }

    #[test]
    fn empty_message_falls_back_to_default_when_loaded() {
        let mut cfg = Config {
            message: " \n ".to_owned(),
            ..Config::default()
        };
        cfg.normalize_loaded();
        assert_eq!(cfg.message, DEFAULT_MESSAGE);
    }

    #[test]
    fn set_from_seconds_round_trips() {
        let mut cfg = Config::default();
        cfg.set_from_seconds(3661);
        assert_eq!((cfg.hours, cfg.minutes, cfg.seconds), (1, 1, 1));
        assert_eq!(cfg.period_label(), "1 小时 1 分钟 1 秒");
        cfg.set_from_seconds(86_400);
        assert_eq!((cfg.hours, cfg.minutes, cfg.seconds), (24, 0, 0));
    }

    #[test]
    fn clock_formatting() {
        assert_eq!(format_clock(0, false), "00:00");
        assert_eq!(format_clock(65, false), "01:05");
        assert_eq!(format_clock(65, true), "00:01:05");
        assert_eq!(format_clock(3661, true), "01:01:01");
    }

    #[test]
    fn period_label_handles_all_units() {
        assert_eq!(period_label(0), "0 秒");
        assert_eq!(period_label(45), "45 秒");
        assert_eq!(period_label(3600), "1 小时");
        assert_eq!(period_label(3600 + 120 + 3), "1 小时 2 分钟 3 秒");
    }

    #[test]
    fn config_round_trip_and_corrupt_fallback() {
        let dir = std::env::temp_dir().join(format!("timer-reminder-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.json");

        let mut cfg = Config::default();
        cfg.set_from_seconds(125);
        cfg.message = "喝口水\n再看看远处".to_owned();
        cfg.sound = false;
        cfg.save_to(&path).unwrap();

        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded, cfg);

        fs::write(&path, "not valid json").unwrap();
        assert!(Config::load_from(&path).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
