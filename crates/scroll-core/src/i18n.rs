use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    ZhCn,
    EnUs,
}

impl Locale {
    pub fn from_code(code: &str) -> Self {
        if code.starts_with("en") {
            Self::EnUs
        } else {
            Self::ZhCn
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }

    fn table(self) -> &'static HashMap<String, String> {
        static ZH: OnceLock<HashMap<String, String>> = OnceLock::new();
        static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
        match self {
            Self::ZhCn => ZH.get_or_init(|| load(include_str!("../locales/zh-CN.json"))),
            Self::EnUs => EN.get_or_init(|| load(include_str!("../locales/en-US.json"))),
        }
    }
}

#[derive(Deserialize)]
struct LocaleFile {
    strings: HashMap<String, String>,
}

fn load(source: &str) -> HashMap<String, String> {
    serde_json::from_str::<LocaleFile>(source)
        .map(|file| file.strings)
        .unwrap_or_default()
}

pub fn tr(locale: Locale, key: &'static str) -> String {
    locale
        .table()
        .get(key)
        .cloned()
        .unwrap_or_else(|| key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_both_languages() {
        assert_eq!(tr(Locale::ZhCn, "app.open_folder"), "打开文件夹");
        assert_eq!(tr(Locale::EnUs, "app.open_folder"), "Open folder");
    }
}
