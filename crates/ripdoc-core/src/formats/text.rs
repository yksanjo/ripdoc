use crate::Block;

pub fn extract(text: &str) -> Vec<Block> {
    super::paragraphs(text)
}
