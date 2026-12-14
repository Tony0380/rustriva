//! Fixed WebView operations. Only the JSON argument tuple varies between calls.

const SCRIPT: &str = include_str!("page.js");

pub fn snapshot(origin: &str, nonce: &str) -> String {
    script(origin, nonce, None, None)
}

pub fn click(origin: &str, nonce: &str, index: u32) -> String {
    script(origin, nonce, Some(index), None)
}

pub fn fill(origin: &str, nonce: &str, index: u32, text: &str) -> String {
    script(origin, nonce, Some(index), Some(text))
}

fn script(origin: &str, nonce: &str, index: Option<u32>, text: Option<&str>) -> String {
    let args = serde_json::to_string(&(origin, nonce, index, text))
        .expect("strings and integers always serialize to JSON");
    format!("{SCRIPT}({args})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn arguments(expression: String) -> Value {
        let args = expression
            .strip_prefix(SCRIPT)
            .unwrap()
            .strip_prefix('(')
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        serde_json::from_str(args).unwrap()
    }

    #[test]
    fn empty_fill_and_zero_index_are_distinct_from_missing_arguments() {
        let origin = "https://example.test";
        assert_eq!(
            arguments(snapshot(origin, "n")),
            json!([origin, "n", null, null])
        );
        assert_eq!(
            arguments(click(origin, "n", 0)),
            json!([origin, "n", 0, null])
        );
        assert_eq!(
            arguments(fill(origin, "n", 0, "")),
            json!([origin, "n", 0, ""])
        );
    }

    #[test]
    fn script_like_input_round_trips_as_data() {
        let text = "\"\\\n\0\u{2028}\u{2029}]); throw Error('test'); //";
        assert_eq!(
            arguments(fill(text, text, 59, text)),
            json!([text, text, 59, text])
        );
    }
}
