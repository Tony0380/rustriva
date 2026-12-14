//! Regular content shortcuts and per-session WebKit rule lists for MCP.

#[cfg(any(target_os = "macos", test))]
pub mod accelerators;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Filter;

#[cfg(any(test, target_os = "macos"))]
fn rules(origins: &std::collections::BTreeSet<String>) -> String {
    use serde_json::json;
    let mut list = vec![json!({
        "trigger": {"url-filter": ".*"},
        "action": {"type": "block"}
    })];
    for site in origins {
        // The browser supplies canonical ASCII origins. Anchor the scheme
        // and require the complete authority, including any nondefault port.
        let mut literal = String::from("^");
        for ch in site.chars() {
            if r"\.^$|?*+()[]{}".contains(ch) {
                literal.push('\\');
            }
            literal.push(ch);
        }
        literal.push('/');
        list.push(json!({
            "trigger": {"url-filter": literal, "url-filter-is-case-sensitive": true},
            "action": {"type": "ignore-previous-rules"}
        }));
    }
    serde_json::Value::Array(list).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exceptions_are_literal_complete_origins_in_one_rule_list() {
        let sites = [
            "http://127.0.0.1:8080",
            "https://[::1]",
            "https://example.test",
        ];
        let input = sites.map(str::to_owned).into();
        let list: Value = serde_json::from_str(&rules(&input)).unwrap();
        let list = list.as_array().unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0]["action"]["type"], "block");
        assert_eq!(list[0]["trigger"]["url-filter"], ".*");
        for (row, filter) in list[1..].iter().zip([
            r"^http://127\.0\.0\.1:8080/",
            r"^https://\[::1\]/",
            r"^https://example\.test/",
        ]) {
            assert_eq!(row["action"]["type"], "ignore-previous-rules");
            assert_eq!(row["trigger"]["url-filter"], filter);
            assert_eq!(row["trigger"]["url-filter-is-case-sensitive"], true);
        }
        let none: Value = serde_json::from_str(&rules(&Default::default())).unwrap();
        assert_eq!(none.as_array().unwrap(), &list[..1]);
    }
}
