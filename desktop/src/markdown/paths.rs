use percent_encoding::{percent_decode_str, percent_encode_byte};

/// Resolve an already Markdown-unescaped URL against an article, not against
/// the process directory. Never treat a URL authority or a drive as a filename.
pub fn resolve(path: &str, url: &str) -> Option<(String, Option<String>)> {
    // Only navigation has a use for the library root. It is not a file
    // destination for rewriting, indexing or reading images.
    resolve_navigation(path, url).filter(|(target, _)| !target.is_empty())
}

pub(crate) fn resolve_navigation(path: &str, url: &str) -> Option<(String, Option<String>)> {
    let (local, fragment) = match url.split_once('#') {
        Some((local, suffix)) => (
            local,
            Some(percent_decode_str(suffix).decode_utf8().ok()?.into_owned()),
        ),
        None => (url, None),
    };
    let file = local.split_once('?').map_or(local, |(file, _)| file);
    if file.is_empty() {
        return (!url.is_empty()).then(|| (path.to_owned(), fragment));
    }
    let decoded = percent_decode_str(file).decode_utf8().ok()?;
    if decoded.starts_with(['/', '\\'])
        || decoded.contains(':')
        || decoded.chars().any(char::is_control)
    {
        return None;
    }

    let mut components: Vec<_> = path.split('/').collect();
    components.pop();
    for part in decoded.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            name => components.push(name),
        }
    }
    Some((components.join("/"), fragment))
}

// Keep readable Unicode names, while ensuring that Markdown punctuation,
// HTML entities and URL separators cannot reinterpret the destination.
fn push_encoded(out: &mut String, value: &str) {
    for c in value.chars() {
        if c.is_ascii() && (c.is_ascii_control() || " %?#&<>[]()|\\\u{60}\"".contains(c)) {
            out.push_str(percent_encode_byte(c as u8));
        } else {
            out.push(c);
        }
    }
}

/// Encode a library path and an optional *decoded* fragment as a Markdown URL.
pub fn relative(path: &str, target: &str, fragment: Option<&str>) -> String {
    let mut result = String::new();
    if path != target || fragment.is_none() {
        let mut dirs: Vec<_> = path.split('/').collect();
        dirs.pop();
        let parts: Vec<_> = target.split('/').collect();
        // The target's last component is a filename even when it equals a
        // directory component of the source.
        let common = dirs
            .iter()
            .zip(&parts[..parts.len() - 1])
            .take_while(|(a, b)| a == b)
            .count();
        for _ in common..dirs.len() {
            result.push_str("../");
        }
        for (index, part) in parts[common..].iter().enumerate() {
            if index > 0 {
                result.push('/');
            }
            push_encoded(&mut result, part);
        }
    }
    if let Some(fragment) = fragment {
        result.push('#');
        push_encoded(&mut result, fragment);
    }
    result
}
