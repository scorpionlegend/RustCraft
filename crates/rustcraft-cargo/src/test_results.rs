//! Parsing of `cargo test` output into a structured summary.
//!
//! `cargo test` prints one `test result:` line per test binary (lib, bins,
//! integration tests, doctests), so counts are summed across lines. Failed
//! test names come from `test <name> ... FAILED` lines.

/// Aggregated results of one cargo test run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestSummary {
    pub passed: u32,
    pub failed: u32,
    pub ignored: u32,
    pub filtered_out: u32,
    /// Names of failed tests, in output order (no duplicates).
    pub failed_tests: Vec<String>,
}

impl TestSummary {
    pub fn is_success(&self) -> bool {
        self.failed == 0
    }

    /// One-line summary for the Test Results panel.
    pub fn summary_line(&self) -> String {
        if self.passed == 0 && self.failed == 0 && self.ignored == 0 {
            return String::new();
        }
        format!(
            "{} passed · {} failed · {} ignored",
            self.passed, self.failed, self.ignored
        )
    }
}

/// Number preceding `word` in one `;`-separated segment.
fn count_before(segment: &str, word: &str) -> Option<u32> {
    let segment = segment.trim();
    if !segment.contains(word) {
        return None;
    }
    segment
        .split_whitespace()
        .find_map(|token| token.parse::<u32>().ok())
}

/// Parse one `test result:` line, returning `(passed, failed, ignored, filtered)`.
pub fn parse_test_result_line(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.split("test result:").nth(1)?;
    let mut passed = 0;
    let mut failed = 0;
    let mut ignored = 0;
    let mut filtered = 0;
    for segment in rest.split(';') {
        if let Some(count) = count_before(segment, "passed") {
            passed += count;
        } else if let Some(count) = count_before(segment, "failed") {
            failed += count;
        } else if let Some(count) = count_before(segment, "ignored") {
            ignored += count;
        } else if let Some(count) = count_before(segment, "filtered out") {
            filtered += count;
        }
    }
    Some((passed, failed, ignored, filtered))
}

/// Extract the test name from `test <name> ... FAILED`.
pub fn failed_test_name(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("test ")?;
    let (name, tail) = rest.split_once(" ... ")?;
    if tail.trim() == "FAILED" {
        Some(name.trim())
    } else {
        None
    }
}

/// Feed one output line into `summary`.
pub fn update_summary(summary: &mut TestSummary, line: &str) {
    if let Some((passed, failed, ignored, filtered)) = parse_test_result_line(line) {
        summary.passed += passed;
        summary.failed += failed;
        summary.ignored += ignored;
        summary.filtered_out += filtered;
    }
    if let Some(name) = failed_test_name(line) {
        if !summary.failed_tests.iter().any(|existing| existing == name) {
            summary.failed_tests.push(name.to_string());
        }
    }
}

/// Parse a complete captured test output.
pub fn parse_test_output<'a>(lines: impl IntoIterator<Item = &'a str>) -> TestSummary {
    let mut summary = TestSummary::default();
    for line in lines {
        update_summary(&mut summary, line);
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "\
running 3 tests
test parser::tests::parses ... ok
test parser::tests::rejects ... FAILED
test parser::tests::roundtrips ... ignored

failures:
    parser::tests::rejects

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.02s

running 2 tests
test bundle::tests::roundtrips_a_project ... ok
test bundle::tests::refuses_overwrite ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.30s
";

    #[test]
    fn aggregates_across_test_binaries() {
        let summary = parse_test_output(OUTPUT.lines());
        assert_eq!(summary.passed, 3);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
        assert_eq!(summary.filtered_out, 5);
        assert!(!summary.is_success());
        assert_eq!(summary.failed_tests, vec!["parser::tests::rejects"]);
    }

    #[test]
    fn successful_run() {
        let summary = parse_test_output(
            ["test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s"]
                .into_iter(),
        );
        assert!(summary.is_success());
        assert_eq!(summary.summary_line(), "12 passed · 0 failed · 0 ignored");
    }

    #[test]
    fn ignores_unrelated_lines() {
        let mut summary = TestSummary::default();
        update_summary(&mut summary, "   Compiling something v0.1.0");
        update_summary(&mut summary, "test foo ... ok");
        assert_eq!(summary, TestSummary::default());
    }

    #[test]
    fn empty_summary_line() {
        assert_eq!(TestSummary::default().summary_line(), "");
    }
}
