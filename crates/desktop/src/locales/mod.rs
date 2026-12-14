use crate::Command;

mod en;
mod it;

pub(super) fn name(command: Command, locale: &str) -> &'static str {
    let translated = |tag: &str| {
        if !tag.eq_ignore_ascii_case("it") {
            return None;
        }
        it::NAMES
            .iter()
            .find_map(|&(key, text)| (key == command && !text.trim().is_empty()).then_some(text))
    };

    let locale = locale.trim();
    translated(locale)
        .or_else(|| {
            let (base, _) = locale.split_once(['-', '_'])?;
            translated(base)
        })
        .unwrap_or_else(|| en::name(command))
}
