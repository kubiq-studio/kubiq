//! The colours of a `.tsx` file, which the modules of a space often are.

/// The component library colours only the types of a `.tsx` file, because its query lacks what JavaScript has.
/// The one of `.ts` has it, and the two grammars differ in the tags alone.
#[cfg(not(target_family = "wasm"))]
pub fn colour_tsx() {
    const TAGS: &str = r#"
(jsx_opening_element name: (identifier) @tag)
(jsx_closing_element name: (identifier) @tag)
(jsx_self_closing_element name: (identifier) @tag)
(jsx_attribute (property_identifier) @attribute)
"#;
    let all = gpui_component::highlighter::LanguageRegistry::singleton();
    if let (Some(mut tsx), Some(ts)) = (all.language("tsx"), all.language("typescript"))
        && !tsx.highlights.ends_with(TAGS)
    {
        tsx.highlights = format!("{}{TAGS}", ts.highlights).into();
        all.register("tsx", &tsx);
    }
}

/// A browser build has no grammar to add tags to.
#[cfg(target_family = "wasm")]
pub fn colour_tsx() {}
