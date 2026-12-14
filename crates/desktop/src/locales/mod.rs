use crate::{Command, settings::Problem};

mod en;
mod it;

pub(super) fn name(command: Command, locale: &str) -> &'static str {
    name_in(command, locale, it::NAMES)
}

pub(super) fn name_in(
    command: Command,
    locale: &str,
    italian: &[(Command, &'static str)],
) -> &'static str {
    localized(locale, || {
        italian
            .iter()
            .find_map(|&(key, text)| (key == command && !text.trim().is_empty()).then_some(text))
    })
    .unwrap_or_else(|| en::name(command))
}

pub(super) fn message(problem: Problem, locale: &str) -> String {
    localized(locale, || Some(it::message(problem))).unwrap_or_else(|| en::message(problem))
}

fn localized<T>(locale: &str, italian: impl Fn() -> Option<T>) -> Option<T> {
    let translated = |tag: &str| tag.eq_ignore_ascii_case("it").then(&italian).flatten();
    let locale = locale.trim();
    translated(locale).or_else(|| {
        let (base, _) = locale.split_once(['-', '_'])?;
        translated(base)
    })
}
