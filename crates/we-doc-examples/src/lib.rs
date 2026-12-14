//! Goal C9 ("all examples are tests"): the ```rust blocks of llms.txt and docs/agent-guide.md and the `we new`
//! template, extracted by build.rs and compiled here against the current `we` facade. A compile error points
//! at `$OUT_DIR/examples.rs`; the comment above the failing module names the doc and line of the block.

include!(concat!(env!("OUT_DIR"), "/examples.rs"));

#[cfg(test)]
mod tests {
    #[test]
    fn docs_have_examples() {
        // llms.txt (the game) + agent-guide.md (common changes); fewer = the extractor or a fence broke
        assert!(super::DOC_EXAMPLES >= 2, "only {} ```rust blocks found", super::DOC_EXAMPLES);
    }
}
