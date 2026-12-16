//! URLs in log lines lose the parts that can hold a key (Phase 3 step W3).

use zycode_llm::http::{text_for_log, url_for_log};

#[test]
fn a_url_keeps_its_scheme_host_and_path() {
    assert_eq!(
        url_for_log("https://api.example.com/v1/chat/completions"),
        "https://api.example.com/v1/chat/completions"
    );
    assert_eq!(
        url_for_log("http://localhost:8080"),
        "http://localhost:8080"
    );
}

#[test]
fn a_url_loses_its_user_name_password_query_and_fragment() {
    assert_eq!(
        url_for_log("https://me:sk-secret@proxy.example.com:8443/v1/models?key=abc&x=1#frag"),
        "https://proxy.example.com:8443/v1/models"
    );
    assert_eq!(
        url_for_log("https://h.example/p#k=v"),
        "https://h.example/p"
    );
    assert_eq!(
        url_for_log("https://h.example?key=abc"),
        "https://h.example"
    );
}

#[test]
fn every_url_in_a_text_is_cleaned_and_the_rest_stays() {
    let text = "Request failed: error sending request for url \
                (https://u:p@a.example/v1?key=abc): connection refused; then HTTP://b.example/x?t=1 and \"https://c.example/?q\"";
    assert_eq!(
        text_for_log(text),
        "Request failed: error sending request for url \
         (https://a.example/v1): connection refused; then HTTP://b.example/x and \"https://c.example/\""
    );
}

#[test]
fn a_text_without_a_url_is_unchanged() {
    assert_eq!(text_for_log("HTTP 429: slow down"), "HTTP 429: slow down");
    assert_eq!(text_for_log(""), "");
}
