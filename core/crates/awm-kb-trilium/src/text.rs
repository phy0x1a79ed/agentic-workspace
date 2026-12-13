//! A text note's HTML as the words a search matches.

/// Tags whose end starts a new line of text.
const BREAKS: [&str; 14] = ["br", "p", "div", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "table"];
/// Tags whose whole body is not text.
const SKIPPED: [&str; 2] = ["script", "style"];

/// `html` as plain text: tags out, block ends as newlines, entities decoded, runs of blank
/// space collapsed.
pub fn of_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&decode(&rest[..lt]));
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if !tag.starts_with('/') && SKIPPED.contains(&name.as_str()) {
            let close = format!("</{name}");
            rest = rest.to_ascii_lowercase().find(&close).map_or("", |i| &rest[i..]);
            continue;
        }
        out.push(if BREAKS.contains(&name.as_str()) { '\n' } else { ' ' });
    }
    out.push_str(&decode(rest));
    tidy(&out)
}

fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let named = end.and_then(|e| entity(&rest[1..e]));
        match (end, named) {
            (Some(e), Some(c)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// Each line with its blank space collapsed, and no empty lines.
pub fn tidy(s: &str) -> String {
    s.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_reads_as_its_words() {
        let html = "<h2>Plan</h2><p>Fish &amp; chips&nbsp;at <b>noon</b></p><script>var x = '<p>';</script><ul><li>one</li><li>two &#x2014; &#8212;</li></ul>&bogus; a < b";
        assert_eq!(of_html(html), "Plan\nFish & chips at noon\none\ntwo \u{2014} \u{2014}\n&bogus; a");
    }
}
