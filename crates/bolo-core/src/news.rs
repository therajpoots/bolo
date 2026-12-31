//! What is new in each version of Bolo, as CHANGELOG.md tells it.
//!
//! The file is built into the program, so what is new can be read without the
//! internet: after an update, in the settings and on the command line.

use serde::Serialize;

const CHANGELOG: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../CHANGELOG.md"));

/// What is new in one version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct News {
    pub version: String,
    /// Markdown, as Bolo also shows it before it installs that version.
    pub text: String,
}

/// Every version that CHANGELOG.md describes, the newest first.
pub fn all() -> Vec<News> {
    parse(CHANGELOG)
}

/// What is new in `version`, if CHANGELOG.md says.
pub fn of(version: &str) -> Option<News> {
    all().into_iter().find(|news| news.version == version)
}

/// Each `## 1.2.3` heading begins the part about that version. Whatever comes
/// before the first one is about the file itself.
fn parse(changelog: &str) -> Vec<News> {
    let changelog = changelog.replace("\r\n", "\n");
    let mut found: Vec<News> = Vec::new();
    for line in changelog.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let version = heading.split_whitespace().next().unwrap_or_default();
            found.push(News {
                version: version.to_owned(),
                text: String::new(),
            });
        } else if let Some(news) = found.last_mut() {
            news.text.push_str(line);
            news.text.push('\n');
        }
    }
    for news in &mut found {
        news.text = news.text.trim().to_owned();
    }
    found.retain(|news| !news.version.is_empty() && !news.text.is_empty());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_version_gets_its_own_part() {
        let changelog = "# What is new\r\n\r\nAbout this file.\r\n\r\n## 9.1.0\r\n\r\n**Faster.**\r\n\r\n- One\r\n- Two\r\n\r\n## 9.0.0 (the first)\r\n\r\n- Hello\r\n";
        assert_eq!(
            parse(changelog),
            [
                News {
                    version: "9.1.0".into(),
                    text: "**Faster.**\n\n- One\n- Two".into()
                },
                News {
                    version: "9.0.0".into(),
                    text: "- Hello".into()
                },
            ]
        );
        assert!(parse("# Nothing yet\n").is_empty());
    }

    /// The release workflow refuses a version without news, and so does this.
    #[test]
    fn this_version_is_described() {
        let news = of(env!("CARGO_PKG_VERSION")).expect("CHANGELOG.md says nothing about this version");
        assert!(news.text.len() > 20);
        assert_eq!(
            all().first().map(|news| news.version.as_str()),
            Some(env!("CARGO_PKG_VERSION"))
        );
    }
}
