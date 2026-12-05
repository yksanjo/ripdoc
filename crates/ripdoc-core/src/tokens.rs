/// Estimate how many LLM tokens a string will use, without loading a
/// tokenizer.
///
/// For English prose, BPE tokenizers (GPT, Claude, Llama) average about four
/// characters per token, and rarely produce fewer tokens than there are
/// words. We take the larger of the two estimates, which tracks real
/// tokenizers within roughly 10-15% on typical prose and errs on the side of
/// smaller chunks. Use an exact tokenizer if you need hard guarantees.
pub fn approx_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    words.max(chars.div_ceil(4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_zero() {
        assert_eq!(approx_tokens(""), 0);
        assert_eq!(approx_tokens("   "), 1); // 3 chars -> ceil(3/4)
    }

    #[test]
    fn prose_estimate_is_reasonable() {
        let text = "The quick brown fox jumps over the lazy dog.";
        // 44 chars -> 11, 9 words -> 9. Real tokenizers give ~10.
        assert_eq!(approx_tokens(text), 11);
    }

    #[test]
    fn short_words_use_word_count() {
        assert_eq!(approx_tokens("a b c d e f g h"), 8);
    }
}
