//! 日志与 URL 中的凭据脱敏工具。

const SENSITIVE_PARAMS: &[&str] = &["tk", "key", "token", "ak", "access_token"];

/// 将 URL 查询参数中的敏感凭据值（`tk`、`key`、`token`、`ak`、`access_token`，忽略大小写）替换为 `***`。
#[must_use]
pub fn redact_url(url: &str) -> String {
    let Some((before_frag, fragment)) = split_once_opt(url, '#') else {
        return redact_before_fragment(url);
    };
    let mut out = redact_before_fragment(before_frag);
    out.push('#');
    out.push_str(fragment);
    out
}

fn split_once_opt(s: &str, ch: char) -> Option<(&str, &str)> {
    s.find(ch).map(|idx| (&s[..idx], &s[idx + 1..]))
}

fn redact_before_fragment(s: &str) -> String {
    let Some((base, query)) = s.split_once('?') else {
        return s.to_owned();
    };
    let mut out = String::with_capacity(s.len());
    out.push_str(base);
    out.push('?');

    for (i, pair) in query.split('&').enumerate() {
        if i > 0 {
            out.push('&');
        }
        if let Some((k, _v)) = pair.split_once('=') {
            let lower = k.to_ascii_lowercase();
            if SENSITIVE_PARAMS.contains(&lower.as_str()) {
                out.push_str(k);
                out.push_str("=***");
            } else {
                out.push_str(pair);
            }
        } else {
            out.push_str(pair);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_all_sensitive_params_and_preserves_others() {
        assert_eq!(
            redact_url("https://example.com/tile?x=1&tk=secret123&y=2"),
            "https://example.com/tile?x=1&tk=***&y=2"
        );
        assert_eq!(
            redact_url("https://example.com/tile?KEY=abc&Token=xyz&AK=999&Access_Token=ppp#frag"),
            "https://example.com/tile?KEY=***&Token=***&AK=***&Access_Token=***#frag"
        );
        assert_eq!(
            redact_url("https://example.com/1/2/3.png"),
            "https://example.com/1/2/3.png"
        );
    }
}
