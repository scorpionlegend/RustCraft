//! Minimal ANSI escape sequence stripping.
//!
//! Compiler output may contain SGR color codes; the IDE's output panel shows
//! plain text, so they are removed before display.

/// Remove ANSI CSI escape sequences (colors, cursor movement) from `input`.
pub fn strip(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            // CSI: ESC [ ... final byte in @..~
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... terminated by BEL or ST
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{7}' {
                        break;
                    }
                    if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Two-character escapes: ESC ( B etc.
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_color_codes() {
        assert_eq!(strip("\u{1b}[31merror\u{1b}[0m: boom"), "error: boom");
        assert_eq!(strip("\u{1b}[1;38;5;208mwarn\u{1b}[m"), "warn");
    }

    #[test]
    fn leaves_plain_text_alone() {
        assert_eq!(strip("plain text"), "plain text");
        assert_eq!(strip("a -> b"), "a -> b");
    }
}
