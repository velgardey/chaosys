//! Static fallback for projects without documented GETs. No imports, execution,
//! URL resolution or guessing of parameters. Router mounts may change the path.
pub(super) fn literal_get(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let tail = [
        "app.get(",
        "router.get(",
        "fastify.get(",
        "@app.get(",
        "@router.get(",
    ]
    .into_iter()
    .find_map(|prefix| line.strip_prefix(prefix))?
    .trim_start();
    let quote = tail.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let (path, rest) = tail[1..].split_once(quote)?;
    if !rest.trim_start().starts_with([',', ')'])
        || !path.starts_with('/')
        || path.len() > 160
        || path.contains("//")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_".contains(&b))
        || super::sensitive(path)
    {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggests_only_static_literal_gets() {
        for line in [
            "  app.get('/catalog', handler)",
            "@router.get(\"/catalog\")",
        ] {
            assert_eq!(literal_get(line), Some("/catalog"));
        }
        for line in [
            "app.post('/catalog', handler)",
            "app.get('/v1/' + id, handler)",
            "router.get('/users/:id', handler)",
            "app.get('/token', f)",
            "app.get('//host', f)",
            "app.get('/../admin', f)",
            "// app.get('/private', f)",
            "app.get('/x?key=1', f)",
        ] {
            assert_eq!(literal_get(line), None);
        }
    }
}
