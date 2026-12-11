//! App attribution for OpenRouter: the request headers that name zycode
//! (`pi_agent_core/adapters/openrouter.py`).
//!
//! OpenRouter puts a request under an app by its request headers. Without `HTTP-Referer` the
//! request shows as an unknown app in the user's activity log. The first request with the
//! headers makes the app page; no sign-up is needed. The headers go only to OpenRouter, so
//! another provider never gets them. `X-OpenRouter-App-Visibility` is not sent, so the app is
//! public.

/// The app's URL: its identity on OpenRouter.
pub const APP_URL: &str = "https://zycode.dev";
/// The name in the logs and rankings.
pub const APP_TITLE: &str = "zycode";
/// Two of OpenRouter's coding categories (at most two in one request).
pub const APP_CATEGORIES: &str = "cli-agent,ide-extension";

/// The headers, with the names in lower case as `http::post` sends them.
pub const ATTRIBUTION_HEADERS: [(&str, &str); 3] = [
    ("http-referer", APP_URL),
    ("x-openrouter-title", APP_TITLE),
    ("x-openrouter-categories", APP_CATEGORIES),
];

/// True when `url` is on OpenRouter's host (`openrouter.ai` or a subdomain of it).
pub fn is_openrouter(url: &str) -> bool {
    let text = url.trim();
    if text.is_empty() {
        return false;
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let Ok(parsed) = reqwest::Url::parse(&with_scheme) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "openrouter.ai" || host.ends_with(".openrouter.ai")
}

/// Add the attribution headers to `headers` for a request to `url` (OpenRouter only). A header
/// that `headers` already names (any case) is kept.
pub fn add_attribution(headers: &mut Vec<(&'static str, String)>, url: &str) {
    if !is_openrouter(url) {
        return;
    }
    for (name, value) in ATTRIBUTION_HEADERS {
        if !headers
            .iter()
            .any(|(have, _)| have.eq_ignore_ascii_case(name))
        {
            headers.push((name, value.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_hosts() {
        for url in [
            "https://openrouter.ai/api/v1/chat/completions",
            "https://openrouter.ai/api/v1/",
            "https://OpenRouter.AI/api/v1/messages",
            "https://eu.openrouter.ai/api/v1",
            "openrouter.ai/api/v1",
            " https://openrouter.ai./api/v1 ",
        ] {
            assert!(is_openrouter(url), "{url}");
        }
    }

    #[test]
    fn other_hosts() {
        for url in [
            "",
            "https://api.openai.com/v1/chat/completions",
            "https://api.deepseek.com/v1",
            "https://notopenrouter.ai/v1",
            "https://openrouter.ai.example.com/v1",
            "https://gateway.test/openrouter.ai/v1",
            "https://user@evil.test/?next=openrouter.ai",
            "http://[::1",
        ] {
            assert!(!is_openrouter(url), "{url}");
        }
    }

    #[test]
    fn the_headers_name_zycode_publicly() {
        let mut headers = Vec::new();
        add_attribution(
            &mut headers,
            "https://openrouter.ai/api/v1/chat/completions",
        );
        assert_eq!(
            headers,
            vec![
                ("http-referer", "https://zycode.dev".to_string()),
                ("x-openrouter-title", "zycode".to_string()),
                (
                    "x-openrouter-categories",
                    "cli-agent,ide-extension".to_string()
                ),
            ]
        );
        assert!(
            !headers
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case("x-openrouter-app-visibility"))
        );
        assert!(APP_CATEGORIES.split(',').count() <= 2);
    }

    #[test]
    fn nothing_for_another_endpoint() {
        let mut headers = vec![("authorization", "Bearer k".to_string())];
        add_attribution(&mut headers, "https://api.openai.com/v1/chat/completions");
        assert_eq!(headers.len(), 1);
    }

    #[test]
    fn a_header_that_is_set_is_kept() {
        let mut headers = vec![("HTTP-Referer", "https://example.test".to_string())];
        add_attribution(
            &mut headers,
            "https://openrouter.ai/api/v1/chat/completions",
        );
        assert_eq!(headers[0].1, "https://example.test");
        assert_eq!(headers.len(), 3);
    }
}
