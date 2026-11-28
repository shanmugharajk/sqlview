//! Numbers and durations the way the UI writes them.

use std::time::Duration;

/// "1 row", "2 rows", "1,024 rows".
pub fn count_of(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {noun}{plural}", format_count(count))
}

/// `1234567` → `1,234,567`.
pub fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// "0.7 ms", "42 ms", "1.25 s".
pub fn format_duration(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

/// The 1-based line and column of byte `offset` in `text`. An offset inside a
/// character, or past the end, counts as the end of that character or text.
pub fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_naturally() {
        assert_eq!(count_of(1, "row"), "1 row");
        assert_eq!(count_of(0, "row"), "0 rows");
        assert_eq!(count_of(1_234_567, "row"), "1,234,567 rows");
    }

    #[test]
    fn durations_keep_useful_precision() {
        assert_eq!(format_duration(Duration::from_micros(700)), "0.7 ms");
        assert_eq!(format_duration(Duration::from_millis(42)), "42 ms");
        assert_eq!(format_duration(Duration::from_millis(1250)), "1.25 s");
    }

    #[test]
    fn line_and_column_handle_any_offset() {
        let text = "SELECT 1;\nSELECT 'é', nme";
        assert_eq!(line_and_column(text, 0), (1, 1));
        assert_eq!(line_and_column(text, 17), (2, 8));
        assert_eq!(
            line_and_column(text, 19),
            (2, 10),
            "inside 'é' rounds to its end"
        );
        assert_eq!(line_and_column(text, 999), (2, 16));
    }
}
