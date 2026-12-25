//! Paths inside a space, as text.

/// Make a relative path plain: `a/./b` is `a/b`. A path that climbs, is absolute, or holds a
/// backslash, a drive or a NUL has no plain form.
pub fn normalize(rel: &str) -> Option<String> {
    if rel.contains('\\') || rel.contains('\0') || rel.starts_with('/') {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}

/// Join `spec` onto the folder of `base` and make it plain. `..` may climb inside the bundle.
pub fn join(base: &str, spec: &str) -> Option<String> {
    if spec.contains('\\') || spec.contains('\0') {
        return None;
    }
    let mut out: Vec<&str> = base.split('/').collect();
    out.pop();
    for part in spec.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}

/// A byte offset as a line and a column, both from 1. The column counts characters.
pub fn place(source: &str, offset: usize) -> (u32, u32) {
    let before = &source.as_bytes()[..offset.min(source.len())];
    let line = before.iter().filter(|b| **b == b'\n').count() as u32 + 1;
    let start = before
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |n| n + 1);
    let col = String::from_utf8_lossy(&before[start..]).chars().count() as u32 + 1;
    (line, col)
}
