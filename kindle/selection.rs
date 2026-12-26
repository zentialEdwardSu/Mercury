// Shared by mercury-agent and mercury-kfx. Four source pages per hex digit,
// low bit first, so even alternating pages of a 100,000-page PDF fit in IPC.
pub fn decode_pages(total: usize, mask: &str) -> Option<Vec<usize>> {
    if !(1..=100_000).contains(&total) || mask.len() != total.div_ceil(4) {
        return None;
    }
    let mut pages = Vec::new();
    for (group, digit) in mask.bytes().enumerate() {
        let bits = (digit as char).to_digit(16)?;
        for bit in 0..4 {
            if bits & (1 << bit) != 0 {
                let page = group * 4 + bit;
                if page >= total {
                    return None;
                }
                pages.push(page);
            }
        }
    }
    (!pages.is_empty()).then_some(pages)
}

pub const TILES: usize = 9;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_mask_is_bounded_nonempty_and_in_reading_order() {
        assert_eq!(decode_pages(10, "512"), Some(vec![0, 2, 4, 9]));
        for invalid in ["", "00", "000", "008", "1-2", "1111"] {
            assert_eq!(decode_pages(10, invalid), None);
        }
        assert_eq!(
            decode_pages(100_000, &"5".repeat(25_000)).unwrap().len(),
            50_000
        );
    }
}
