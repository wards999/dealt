//! Names for attachments saved to disk.

/// A file name chosen by a stranger, made safe to suggest in a save dialog: no
/// folders, no hidden direction changes, nothing Windows treats specially.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    // Keep the end: it holds the extension, which tells the user what it is.
    let skip = cleaned.chars().count().saturating_sub(150);
    let mut name: String = cleaned.chars().skip(skip).collect();
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    if name.is_empty() {
        name = "attachment".into();
    } else if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        name.insert(0, '_');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn names_cannot_leave_the_chosen_folder_or_mislead() {
        for (raw, safe) in [
            ("invoice.pdf", "invoice.pdf"),
            ("räkning 日本.pdf", "räkning 日本.pdf"),
            ("../../evil.exe", "_.._evil.exe"),
            ("C:\\Windows\\x.dll", "C__Windows_x.dll"),
            ("photo\u{202e}gnp.exe", "photognp.exe"),
            ("a.txt:hidden.exe", "a.txt_hidden.exe"),
            ("con.txt", "_con.txt"),
            ("LPT1", "_LPT1"),
            ("name.exe. . ", "name.exe"),
            ("...", "attachment"),
            ("", "attachment"),
        ] {
            assert_eq!(safe_name(raw), safe, "{raw:?}");
        }
        assert!(safe_name(&format!("{}.pdf", "x".repeat(400))).ends_with("x.pdf"));
    }
}
