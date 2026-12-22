//! Offline, version-matched help; built into the executable.
use clap::ValueEnum;

const MANUAL: &str = include_str!("../docs/MANUAL.md");

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Topic {
    Kurulum,
    Ayarlar,
    Komutlar,
    Guvenlik,
}

impl Topic {
    fn heading(self) -> &'static str {
        match self {
            Self::Kurulum => "## kurulum",
            Self::Ayarlar => "## ayarlar",
            Self::Komutlar => "## komutlar",
            Self::Guvenlik => "## guvenlik",
        }
    }
}

/// Render all guidance or a single section. The config topic also contains the
/// current example/reference rather than duplicating it in the user guide.
pub(crate) fn render(topic: Option<Topic>) -> String {
    let Some(topic) = topic else {
        return MANUAL.to_owned();
    };
    let heading = topic.heading();
    let (_, section) = MANUAL.split_once(heading).expect("manual section missing");
    let section = section.split("\n## ").next().unwrap_or(section);
    let mut text = format!("{heading}{}\n", section.trim_end());
    if matches!(topic, Topic::Ayarlar) {
        text.push_str("\n### Tam örnek config (yer tutucuları değiştirin)\n\n");
        text.push_str(include_str!("../settings.example.json"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_exists_and_has_content() {
        for topic in Topic::value_variants() {
            let text = render(Some(*topic));
            assert!(text.starts_with(topic.heading()));
            assert!(text.len() > 100, "{topic:?}");
        }
    }
}
