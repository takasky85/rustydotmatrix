//! Page range text such as "1-3,5".

/// 1-based page numbers and ranges -> 0-based indices below `n`, in the order written, without repeats.
pub fn parse_pages(spec: &str, n: usize) -> Result<Vec<usize>, String> {
    let mut out: Vec<usize> = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let num = |t: &str| t.trim().parse::<usize>().ok().filter(|&v| v >= 1).ok_or_else(|| format!("'{part}' is not a page or a range"));
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (num(a)?, num(b)?),
            None => {
                let v = num(part)?;
                (v, v)
            }
        };
        if a > b {
            return Err(format!("'{part}' runs backwards"));
        }
        for p in a..=b.min(n) {
            if !out.contains(&(p - 1)) {
                out.push(p - 1);
            }
        }
    }
    if out.is_empty() {
        return Err(format!("no such pages (the document has {n})"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::parse_pages;

    #[test]
    fn ranges() {
        assert_eq!(parse_pages("1-3,5", 10).unwrap(), vec![0, 1, 2, 4]);
        assert_eq!(parse_pages("9-20, 9", 10).unwrap(), vec![8, 9]);
        assert!(parse_pages("", 10).is_err());
        assert!(parse_pages("0", 10).is_err());
        assert!(parse_pages("3-1", 10).is_err());
        assert!(parse_pages("x", 10).is_err());
        assert!(parse_pages("11", 10).is_err());
    }
}
