//! How deep the elements of an XML text nest, before a parser reads it.
//!
//! `roxmltree` and `usvg` recurse, so deep nesting ends the process and nothing can catch it. This
//! reader follows `roxmltree` token by token up to the first error of the parser. So the parser
//! never goes deeper than the answer. **What this reader cannot follow is an error**, never a depth
//! that is too small.

/// Why a text has no known depth.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unclear {
    /// A tag, a comment or a quoted value has no end.
    NoEnd,
    /// The document type has declarations of its own, which can hold entities.
    Declarations,
}

impl std::fmt::Display for Unclear {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Unclear::NoEnd => "a tag, a comment or a quoted value has no end",
            Unclear::Declarations => "the document type has declarations of its own",
        })
    }
}

/// The deepest nesting of the elements in `text`.
pub fn depth(text: &str) -> Result<usize, Unclear> {
    let (mut depth, mut most) = (0usize, 0);
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        // A tag in one of these is text.
        let opaque = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find(|(open, _)| rest.starts_with(open));
        if let Some((open, close)) = opaque {
            let inside = &rest[open.len()..];
            let end = inside.find(close).ok_or(Unclear::NoEnd)?;
            rest = &inside[end + close.len()..];
            continue;
        }
        let declares = rest.starts_with("<!");
        let mut quote = None;
        let end = rest.bytes().position(|byte| {
            match quote {
                Some(open) if byte == open => quote = None,
                None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
                _ => {}
            }
            quote.is_none() && (byte == b'>' || (declares && byte == b'['))
        });
        let end = end.ok_or(Unclear::NoEnd)?;
        let tag = &rest[..end];
        if declares {
            if rest.as_bytes()[end] == b'[' {
                return Err(Unclear::Declarations);
            }
        } else if tag.starts_with("</") {
            depth = depth.saturating_sub(1);
        } else if !tag.ends_with('/') {
            depth += 1;
            most = most.max(depth);
        }
        rest = &rest[end + 1..];
    }
    Ok(most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_elements_nest() {
        assert_eq!(depth("<a><b/><b><c x='>' y=\"'/>\"></c></b></a>"), Ok(3));
        assert_eq!(
            depth("<?xml version='1.0'?><!-- <a><b> --><a><![CDATA[<b><c>]]></a>"),
            Ok(1)
        );
        let public = "<!DOCTYPE svg PUBLIC \"-//W3C//DTD [SVG]>\" 'http://x'><svg/>";
        assert_eq!(depth(public), Ok(0));
    }

    #[test]
    fn what_it_cannot_follow_is_an_error() {
        for text in [
            "<a",
            "<a b='>",
            "<!-- a",
            "<!-->",
            "<![CDATA[ ]>",
            "<? a >",
            "<!DOCTYPE a",
        ] {
            assert_eq!(depth(text), Err(Unclear::NoEnd), "{text}");
        }
        for text in [
            "<!DOCTYPE a [ <!-- ' --> ]><a>",
            "<!DOCTYPE a [<!ENTITY b 'c'>]><a/>",
        ] {
            assert_eq!(depth(text), Err(Unclear::Declarations), "{text}");
        }
    }

    /// The count and the parser read the same text. Pieces that can confuse a reader stand in each
    /// order, and the parser never finds an element deeper than the count.
    #[test]
    fn the_parser_never_goes_deeper() {
        const PIECES: &[&str] = &[
            "<a>",
            "</a>",
            "<a/>",
            "<a b='>'>",
            "<a b=\"/\">",
            "<a b='1' b='2'>",
            "<A>",
            "<x:a xmlns:x='y'>",
            "<!--",
            "-->",
            "--!>",
            "<!-->",
            "<![CDATA[",
            "]]>",
            "<?p",
            "?>",
            "<?p > <!-- ?>",
            "'",
            "\"",
            ">",
            "\0",
            "<!DOCTYPE a>",
            "<!DOCTYPE a [ <!-- ' --> ]>",
        ];
        let mut state = 1u32;
        let mut parsed = 0;
        for _ in 0..60_000 {
            let mut text = String::new();
            // xorshift
            for _ in 0..8 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                text.push_str(PIECES[state as usize % PIECES.len()]);
            }
            let text = format!("<r>{text}</r>");
            let options = roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            };
            let Ok(document) = roxmltree::Document::parse_with_options(&text, options) else {
                continue;
            };
            parsed += 1;
            let deepest = document
                .descendants()
                .filter(|node| node.is_element() && node.has_children())
                .map(|node| node.ancestors().filter(|it| it.is_element()).count())
                .max()
                .unwrap_or(0);
            assert!(depth(&text).is_ok_and(|most| most >= deepest), "{text}");
        }
        assert!(parsed > 50, "{parsed}");
    }
}
