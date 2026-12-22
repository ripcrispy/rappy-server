//! Operator word filter: every ASCII case-insensitive occurrence of a listed word is replaced by `*` of the same
//! length, in room chat, simple mail and game names.
//! shortcut: plain substring matching; colour escapes or spacing inside a word get past it, and a short word also
//! masks longer words containing it. Upgrade to word-boundary and normalised matching if operators need it.

use std::borrow::Cow;

#[derive(Debug, Default, Clone)]
pub struct WordFilter {
    /// Lowercased, non-empty.
    words: Vec<Vec<u8>>,
}

impl WordFilter {
    pub fn new<S: AsRef<str>>(words: &[S]) -> Self {
        Self {
            words: words
                .iter()
                .map(|w| w.as_ref().as_bytes().to_ascii_lowercase())
                .filter(|w| !w.is_empty())
                .collect(),
        }
    }

    pub fn apply<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        if self.words.is_empty() {
            return Cow::Borrowed(text);
        }
        let lower = text.to_ascii_lowercase();
        let mut hit = vec![false; text.len()];
        for w in &self.words {
            for (i, window) in lower.windows(w.len()).enumerate() {
                if window == w.as_slice() {
                    hit[i..i + w.len()].fill(true);
                }
            }
        }
        if !hit.contains(&true) {
            return Cow::Borrowed(text);
        }
        Cow::Owned(
            text.iter()
                .zip(&hit)
                .map(|(&b, &h)| if h { b'*' } else { b })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_case_insensitively_and_keeps_the_rest() {
        let f = WordFilter::new(&["darn", "heck"]);
        assert_eq!(
            &*f.apply(b"\tEDARN it, what the Heck"),
            b"\tE**** it, what the ****"
        );
        assert!(
            matches!(f.apply(b"\tEhello"), Cow::Borrowed(_)),
            "untouched text is not copied"
        );
        assert_eq!(&*f.apply(b"darndarn"), b"********", "repeats");
        let overlap = WordFilter::new(&["aba"]);
        assert_eq!(&*overlap.apply(b"ababa"), b"*****", "overlaps");
        assert!(matches!(
            WordFilter::default().apply(b"darn"),
            Cow::Borrowed(_)
        ));
    }
}
