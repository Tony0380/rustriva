use super::{Language::*, Value::*, *};
use crate::{Command, locales::name_in};

fn id(n: u128) -> NonZeroU128 {
    NonZeroU128::new(n).unwrap()
}

fn save(settings: &mut Preferences, intent: u128, value: Value) -> Apply {
    let change = settings.prepare(id(intent), value.clone()).unwrap();
    settings
        .commit(change, |c| c.intent() == id(intent) && c.value() == &value)
        .unwrap()
}

#[test]
fn v11_missing_label_and_late_receipt_after_policy_override() {
    let imported = BTreeMap::from([
        ("future.title".into(), "Caffè e tè".as_bytes().to_vec()),
        (
            "future.workspace".into(),
            id(38).get().to_be_bytes().to_vec(),
        ),
    ]);
    let mut prefs = Preferences::new(id(1), imported.clone()).unwrap();
    assert_eq!(prefs.locale("en-GB"), "en-GB");
    let web = save(&mut prefs, 1, WebLanguages(vec![Italian, English]));
    let spelling = save(&mut prefs, 2, SpellingLanguages(vec![English]));
    let translate = save(&mut prefs, 3, NeverPrompt(vec![Italian]));
    let old = save(&mut prefs, 4, Locale(Some(Italian)));
    let locale = prefs.locale("en-GB");
    assert_eq!(locale, "it");
    // Drop exactly one label from the two commands in this scripted view.
    let sparse = [(Command::NewTab, Command::NewTab.accessible_name(locale))];
    assert_eq!(
        name_in(Command::NewTab, locale, &sparse),
        "Apri una nuova scheda"
    );
    assert_eq!(name_in(Command::CloseTab, locale, &sparse), "Close tab");
    assert_eq!(prefs.locale("en-GB"), "it");

    let change = prefs.prepare(id(5), Locale(None)).unwrap();
    let managed = prefs
        .policy("ui.locale", 1, Some(Locale(Some(English))))
        .unwrap();
    assert_eq!(
        prefs.commit(change, |_| panic!("locked write")),
        Err(Problem::Managed)
    );
    assert_eq!(
        prefs.acknowledge(&old, Readback::Applied(old.value().clone())),
        Err(Problem::Stale)
    );
    let reading = prefs.read("ui.locale").unwrap();
    assert_eq!(reading.source, Source::Policy);
    assert_eq!(reading.requested, Some(Locale(Some(Italian))));
    assert_eq!(reading.confirmed(), None);
    assert_eq!(prefs.locale("it-IT"), "en");
    prefs
        .acknowledge(&managed, Readback::Applied(Locale(Some(English))))
        .unwrap();
    assert_eq!(
        prefs.read("ui.locale").unwrap().confirmed(),
        Some(managed.value())
    );
    assert_eq!(prefs.policy("ui.locale", 1, None), Err(Problem::Stale));
    let unlocked = prefs.policy("ui.locale", 2, None).unwrap();
    assert_eq!(unlocked.value(), old.value());
    assert_eq!(
        prefs.acknowledge(&old, Readback::Applied(old.value().clone())),
        Err(Problem::Stale)
    );
    for ticket in [web, spelling, translate] {
        assert_eq!(prefs.read(ticket.value().key()).unwrap().effective, ticket);
    }
    assert_eq!(prefs.unknown(), &imported);
}

#[test]
fn only_registered_typed_values_can_commit_and_only_current_readback_can_confirm() {
    use StartupMode::{NewTab, RestorePlaceholders};

    let mut a = Preferences::new(id(1), BTreeMap::new()).unwrap();
    let mut b = Preferences::new(id(2), BTreeMap::new()).unwrap();
    for key in ["unknown", "site.grants", "security.policy"] {
        assert_eq!(a.read(key), Err(Problem::Invalid));
        assert_eq!(a.policy(key, 1, Some(Locale(None))), Err(Problem::Invalid));
    }
    assert_eq!(
        a.policy("ui.locale", 1, Some(Startup(RestorePlaceholders))),
        Err(Problem::Invalid)
    );
    assert!(matches!(
        a.prepare(id(3), WebLanguages(vec![])),
        Err(Problem::Invalid)
    ));
    let change = a.prepare(id(4), Startup(NewTab)).unwrap();
    assert_eq!(
        b.commit(change, |_| panic!("foreign profile")),
        Err(Problem::Stale)
    );
    let change = a.prepare(id(5), Startup(NewTab)).unwrap();
    assert_eq!(a.commit(change, |_| false), Err(Problem::SaveFailed));
    assert_eq!(a.read("startup.restore").unwrap().source, Source::Default);

    let delayed = a.prepare(id(6), Startup(RestorePlaceholders)).unwrap();
    let ticket = save(&mut a, 7, Startup(NewTab));
    assert_eq!(ticket.executor(), Executor::NextStartup);
    assert_eq!(
        a.commit(delayed, |_| panic!("stale revision")),
        Err(Problem::Stale)
    );
    a.acknowledge(&ticket, Readback::RestartRequired).unwrap();
    assert_eq!(
        a.read("startup.restore").unwrap().status,
        Status::RestartRequired
    );
    let newer = save(&mut a, 8, Startup(RestorePlaceholders));
    assert_eq!(
        a.acknowledge(&ticket, Readback::Failed),
        Err(Problem::Stale)
    );
    a.acknowledge(&newer, Readback::Applied(Startup(NewTab)))
        .unwrap();
    assert_eq!(
        a.read("startup.restore").unwrap().status,
        Status::Failed(Problem::ApplyFailed)
    );
    let unsupported = save(&mut a, 9, NeverPrompt(vec![Italian]));
    a.acknowledge(&unsupported, Readback::Unsupported).unwrap();
    assert_eq!(
        a.read("translation.preferences").unwrap().status,
        Status::Unsupported
    );
    assert_eq!(
        a.acknowledge(&unsupported, Readback::Failed),
        Err(Problem::Stale)
    );
}

#[test]
fn daily_preferences_default_to_restore_off_and_actual_size() {
    let mut prefs = Preferences::new(id(1), BTreeMap::new()).unwrap();
    let defaults = [
        Startup(StartupMode::RestorePlaceholders),
        Search(SearchProvider::Off),
        Value::ContentZoom(super::ContentZoom::default()),
    ];
    for default in defaults {
        let reading = prefs.read(default.key()).unwrap();
        assert_eq!(reading.effective.value(), &default);
        assert_eq!(reading.source, Source::Default);
    }
    for outside in [0, 79, 151, u16::MAX] {
        assert_eq!(super::ContentZoom::new(outside), Err(Problem::Invalid));
    }
    for (percent, factor) in [(80, 0.8), (100, 1.0), (150, 1.5)] {
        let zoom = super::ContentZoom::new(percent).unwrap();
        assert_eq!(zoom.percent(), percent);
        assert!((zoom.factor() - factor).abs() < f64::EPSILON);
    }

    let search = Search(SearchProvider::DuckDuckGo);
    let change = prefs.prepare(id(1), search.clone()).unwrap();
    assert_eq!(prefs.commit(change, |_| false), Err(Problem::SaveFailed));
    assert_eq!(
        prefs.read(search.key()).unwrap().effective.value(),
        &Search(SearchProvider::Off)
    );
    let ticket = save(&mut prefs, 2, search.clone());
    assert_eq!(prefs.read(search.key()).unwrap().confirmed(), None);
    prefs
        .acknowledge(&ticket, Readback::Applied(search.clone()))
        .unwrap();
    assert_eq!(prefs.read(search.key()).unwrap().confirmed(), Some(&search));
}

#[test]
fn validation_returns_safe_localized_complete_messages_and_retry_classes() {
    let settings = Preferences::new(id(1), BTreeMap::new()).unwrap();
    for value in [
        WebLanguages(vec![Italian, Italian]),
        SpellingLanguages(vec![English, English]),
        NeverPrompt(vec![Italian, Italian]),
    ] {
        let Err(error) = settings.prepare(id(1), value) else {
            panic!("duplicate accepted")
        };
        assert_eq!(error.retry(), RetryClass::Blocked);
        assert_eq!(error.message("it_CH"), "Rimuovi una lingua duplicata.");
        assert_eq!(
            error.message("unsupported"),
            "Remove one duplicate language."
        );
    }
    assert_eq!(
        Problem::DuplicateLanguages(2).message("IT-it"),
        "Rimuovi 2 lingue duplicate."
    );
    assert_eq!(Problem::Stale.retry(), RetryClass::Refresh);
    assert_eq!(Problem::SaveFailed.retry(), RetryClass::Retry);
}
