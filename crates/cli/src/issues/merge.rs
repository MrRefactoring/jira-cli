use similar::{DiffTag, TextDiff};
use std::time::Duration;

pub(super) fn markdown(base: &str, local: &str, server: &str) -> Option<String> {
    if local == server || server == base {
        return Some(local.into());
    }
    if base == local {
        return Some(server.into());
    }
    let base = base.split('\n').collect::<Vec<_>>();
    let mut edits = vec![];
    for side in [local, server] {
        let lines = side.split('\n').collect::<Vec<_>>();
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(100))
            .diff_slices(&base, &lines);
        for op in diff.ops().iter().filter(|op| op.tag() != DiffTag::Equal) {
            edits.push((op.old_range(), lines[op.new_range()].to_vec()));
        }
    }
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    edits.dedup();
    let mut result = vec![];
    let mut cursor = 0;
    let mut inserted = None;
    for (range, replacement) in edits {
        if range.start < cursor || (range.is_empty() && inserted == Some(range.start)) {
            return None;
        }
        inserted = range.is_empty().then_some(range.start);
        result.extend_from_slice(&base[cursor..range.start]);
        result.extend(replacement);
        cursor = range.end;
    }
    result.extend_from_slice(&base[cursor..]);
    Some(result.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combines_independent_changes() {
        assert_eq!(
            markdown("a\nb\nc", "A\nb\nc", "a\nB\nc").as_deref(),
            Some("A\nB\nc")
        );
        assert_eq!(
            markdown("a\nb\nc", "b\nc", "a\nb\nc\nd").as_deref(),
            Some("b\nc\nd")
        );
        assert_eq!(
            markdown("a\nb\nc", "A\nb\nC", "A\nb\nc").as_deref(),
            Some("A\nb\nC")
        );
    }
    #[test]
    fn refuses_ambiguous_edits() {
        assert_eq!(markdown("a\nb", "x\nb", "y\nb"), None);
        assert_eq!(markdown("a\nb", "a\nx\nb", "a\ny\nb"), None);
        assert_eq!(markdown("a\nb", "b", "A\nb"), None);
    }
}
