//! Additional WebView2 request checks for disposable MCP content views.
use crate::options::Access;

const FAILED: &str = "Cannot secure the agent WebView.";

pub fn install(view: &wry::WebView, access: &Access) -> Result<(), String> {
    let Access::Agent(_) = access else {
        return Err(FAILED.into());
    };
    let policy = access.clone();
    rustriva_webview2_filter::install(view, move |uri| policy.allows(uri))
        .map_err(|_| FAILED.to_owned())
}
