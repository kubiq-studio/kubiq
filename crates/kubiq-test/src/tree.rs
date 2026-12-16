//! Discovery merged with results, and the parents an id implies.
//!
//! An id has a structure the adapters share: `file > describe > test` (Node), `path::Class::test`
//! or `crate::mod::test` (pytest, Rust), `Class#method` (Java) and `pkg/TestX/sub` (Go). A node an
//! id implies and discovery did not list is synthesized from that structure.

use std::collections::HashSet;

use crate::{ItemKind, Location, TestItem, TestResult};

/// Split on `sep` outside square brackets, so a parameter such as `t[a::b]` stays whole.
pub fn split_top<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let (mut depth, mut start, mut i) = (0i32, 0, 0);
    while i < s.len() {
        let rest = &s[i..];
        if depth == 0 && rest.starts_with(sep) {
            out.push(&s[start..i]);
            i += sep.len();
            start = i;
            continue;
        }
        match rest.as_bytes()[0] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    out.push(&s[start..]);
    out
}

/// True when a Go path segment names a test function.
pub fn is_go_test_segment(seg: &str) -> bool {
    ["Test", "Example", "Fuzz", "Benchmark"]
        .iter()
        .any(|p| seg.starts_with(p))
}

/// The nodes an id implies, from the top down: `(id, label, kind)`. The last one is the test.
pub fn chain(id: &str) -> Vec<(String, String, ItemKind)> {
    let (sep, parts): (&str, Vec<&str>) = if id.contains(" > ") {
        (" > ", split_top(id, " > "))
    } else if let Some((class, method)) = id.split_once('#') {
        return vec![
            (class.to_string(), class.to_string(), ItemKind::Module),
            (id.to_string(), method.to_string(), ItemKind::Test),
        ];
    } else if id.contains("::") {
        ("::", split_top(id, "::"))
    } else {
        return go_chain(id);
    };
    let last = parts.len() - 1;
    let mut acc = String::new();
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            acc.push_str(sep);
        }
        acc.push_str(p);
        let kind = if i == last {
            ItemKind::Test
        } else if i == 0 && (p.contains('/') || p.contains('.')) {
            ItemKind::File
        } else {
            ItemKind::Module
        };
        out.push((acc.clone(), p.to_string(), kind));
    }
    out
}

fn go_chain(id: &str) -> Vec<(String, String, ItemKind)> {
    let segs: Vec<&str> = id.split('/').collect();
    let Some(t) = segs.iter().position(|s| is_go_test_segment(s)) else {
        return vec![(id.to_string(), id.to_string(), ItemKind::Test)];
    };
    let mut out = Vec::new();
    if t > 0 {
        let pkg = segs[..t].join("/");
        out.push((pkg.clone(), pkg, ItemKind::Module));
    }
    let mut acc = segs[..t].join("/");
    for (i, s) in segs[t..].iter().enumerate() {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(s);
        let kind = if i == 0 {
            ItemKind::Test
        } else {
            ItemKind::Case
        };
        out.push((acc.clone(), s.to_string(), kind));
    }
    out
}

struct Builder {
    items: Vec<TestItem>,
    seen: HashSet<String>,
}

impl Builder {
    fn new(items: &[TestItem]) -> Builder {
        Builder {
            seen: items.iter().map(|i| i.id.clone()).collect(),
            items: items.to_vec(),
        }
    }

    /// Add the test and the parents it implies, unless already there.
    fn add(&mut self, id: &str, label: Option<&str>, loc: Option<&Location>) {
        let chain = chain(id);
        let mut parent: Option<String> = None;
        let last = chain.len() - 1;
        for (i, (cid, clabel, kind)) in chain.into_iter().enumerate() {
            if self.seen.insert(cid.clone()) {
                let is_leaf = i == last;
                let location = if is_leaf {
                    loc.cloned()
                } else if kind == ItemKind::File {
                    loc.map(|l| Location {
                        file: l.file.clone(),
                        line: None,
                    })
                } else {
                    None
                };
                self.items.push(TestItem {
                    label: if is_leaf {
                        label.map_or(clabel, str::to_string)
                    } else {
                        clabel
                    },
                    id: cid.clone(),
                    kind,
                    parent: parent.clone(),
                    location,
                });
            }
            parent = Some(cid);
        }
    }
}

/// The tree an id list implies. Adapters build their discovery from it.
pub fn from_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<TestItem> {
    let mut b = Builder::new(&[]);
    for id in ids {
        b.add(id, None, None);
    }
    b.items
}

/// Discovery plus results. A result adds the nodes discovery missed. The order is stable:
/// discovered items first, in their order, then the new ones in result order.
pub fn merge(discovered: &[TestItem], results: &[TestResult]) -> Vec<TestItem> {
    let mut b = Builder::new(discovered);
    for r in results {
        b.add(&r.id, Some(&r.label), r.location.as_ref());
    }
    b.items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;

    fn result(id: &str) -> TestResult {
        TestResult {
            id: id.into(),
            label: id.rsplit([':', '/', '>', ' ']).next().unwrap().into(),
            status: Status::Passed,
            duration_ms: None,
            message: None,
            expected: None,
            actual: None,
            location: None,
            stack: None,
            output: None,
        }
    }

    #[test]
    fn chains() {
        let c = chain("tests/a.py::TestX::test_y[1::2]");
        let ids: Vec<_> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(
            ids,
            [
                "tests/a.py",
                "tests/a.py::TestX",
                "tests/a.py::TestX::test_y[1::2]"
            ]
        );
        assert_eq!(c[0].2, ItemKind::File);
        assert_eq!(c[1].2, ItemKind::Module);
        assert_eq!(c[2].2, ItemKind::Test);
        let c = chain("a.test.ts > outer > inner");
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].2, ItemKind::File);
        let c = chain("example.com/m/pkg/TestX/sub");
        assert_eq!(c[0].0, "example.com/m/pkg");
        assert_eq!(c[1].0, "example.com/m/pkg/TestX");
        assert_eq!(c[2].2, ItemKind::Case);
        assert_eq!(chain("com.A#m")[0].0, "com.A");
    }

    #[test]
    fn merge_adds_missing_in_order() {
        let found = from_ids(["a.py::T::one"]);
        assert_eq!(found.len(), 3);
        let merged = merge(&found, &[result("a.py::T::one"), result("a.py::T::two")]);
        assert_eq!(merged.len(), 4);
        assert_eq!(merged[3].id, "a.py::T::two");
        assert_eq!(merged[3].parent.as_deref(), Some("a.py::T"));
        assert_eq!(merged[..3], found[..]);
    }

    #[test]
    fn merge_synthesizes_parents() {
        let merged = merge(&[], &[result("crate::m::t")]);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].parent, None);
        assert_eq!(merged[2].parent.as_deref(), Some("crate::m"));
    }
}
