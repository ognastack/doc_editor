//! How many lines a change of a note's text added and removed, as the activity log counts
//! them. (The agent panel's change list, in `doc_agent`, keeps its own copy: that crate
//! depends on no other workspace crate. `doc_ui` tests that the two agree.)

/// Lines added and removed between two texts: the common first and last lines are left out
/// and the rest counted. Exact for one changed region, an upper bound for scattered edits.
pub fn line_stats(before: &str, after: &str) -> (usize, usize) {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    (new.len() - prefix - suffix, old.len() - prefix - suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_changed_region() {
        assert_eq!(line_stats("a\nb\n", "a\nB\nc\n"), (2, 1));
        assert_eq!(line_stats("", "x\n"), (1, 0));
        assert_eq!(line_stats("same\n", "same\n"), (0, 0));
        assert_eq!(line_stats("a\nb\nc\n", "a\nc\n"), (0, 1));
    }
}
