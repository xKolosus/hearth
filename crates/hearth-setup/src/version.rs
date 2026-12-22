//! Versions as Hearth writes them: 0.2.0.

/// `None` unless it is two to four numbers with dots between them.
pub fn parse(text: &str) -> Option<Vec<u32>> {
    let parts: Vec<u32> = text.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (2..=4).contains(&parts.len()).then_some(parts)
}

/// Whether `a` is newer than `b`; false when one of them cannot be read.
pub fn newer(a: &str, b: &str) -> bool {
    match (parse(a), parse(b)) {
        (Some(mut a), Some(mut b)) => {
            a.resize(4, 0);
            b.resize(4, 0);
            a > b
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0") && !newer("0.2", "0.2.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("next", "0.1.0"));
        assert!(parse("1").is_none() && parse("0.2.0-rc1").is_none());
    }
}
