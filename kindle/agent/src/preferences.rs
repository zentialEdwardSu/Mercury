//! Kindle exposes shell assignments in its locale file. Parse them as data.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    Chinese,
}

fn system_locale(config: &str) -> Option<&str> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| {
            config.lines().find_map(|line| {
                let line = line.trim();
                let (name, value) = line
                    .strip_prefix("export ")
                    .unwrap_or(line)
                    .split_once('=')?;
                let value = value.trim().trim_matches(['"', '\'']);
                (name.trim() == key && !value.is_empty()).then_some(value)
            })
        })
}

impl Language {
    pub fn resolve(self, system: &str) -> &'static str {
        let zh = self == Self::Chinese
            || (self == Self::System
                && system
                    .split(['_', '-', '.', '@'])
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("zh")));
        if zh { "zh-CN" } else { "en" }
    }

    #[cfg(target_os = "linux")]
    pub fn current(self) -> &'static str {
        let config = std::fs::read_to_string("/var/local/system/locale").unwrap_or_default();
        let env = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        self.resolve(system_locale(&config).unwrap_or(&env))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_selection_uses_the_reader_then_english() {
        let config = "export LANG=en_US\nLC_ALL=\"zh_CN.UTF-8\"\n";
        assert_eq!(
            Language::System.resolve(system_locale(config).unwrap()),
            "zh-CN"
        );
        assert_eq!(Language::System.resolve("zh-Hans"), "zh-CN");
        assert_eq!(Language::System.resolve("es_ES"), "en");
        assert_eq!(Language::System.resolve(""), "en");
        assert_eq!(Language::Chinese.resolve("en_US"), "zh-CN");
        assert_eq!(Language::English.resolve("zh_CN"), "en");
        for value in ["system", "en", "zh-CN"] {
            let language: Language = serde_json::from_value(value.into()).unwrap();
            assert_eq!(serde_json::to_value(language).unwrap(), value);
        }
        assert!(serde_json::from_str::<Language>(r#""de""#).is_err());
    }
}
