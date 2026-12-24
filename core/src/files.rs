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

/// Kinds of file that can be handed straight to their program: documents,
/// pictures and media, nothing that runs or carries macros or scripts.
pub fn can_open(name: &str) -> bool {
    const SAFE: [&str; 27] = [
        "pdf", "txt", "csv", "md", "docx", "xlsx", "pptx", "odt", "ods", "odp", "png", "jpg", "jpeg", "gif", "webp",
        "bmp", "tif", "tiff", "heic", "mp3", "m4a", "wav", "ogg", "mp4", "m4v", "mov", "webm",
    ];
    name.rsplit_once('.').is_some_and(|(_, e)| SAFE.contains(&e.to_ascii_lowercase().as_str()))
}

/// The name itself, or `name (1).ext` and so on while `taken` says it is in use.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    std::iter::once(name.to_string())
        .chain((1..).map(|n| format!("{stem} ({n}){extension}")))
        .find(|n| !taken(n))
        .expect("the numbers do not run out")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_harmless_kinds_are_opened() {
        assert!(can_open("a.PDF") && can_open("photo.final.jpeg"));
        for bad in ["a.exe", "a.pdf.exe", "a.docm", "a.html", "a.svg", "a.js", "a.lnk", "pdf", "a.doc", "a.url", "a."] {
            assert!(!can_open(bad), "{bad}");
        }
    }

    #[test]
    fn names_are_numbered_instead_of_overwritten() {
        assert_eq!(free_name("a.b.txt", |_| false), "a.b.txt");
        assert_eq!(free_name("a.b.txt", |n| n != "a.b (2).txt"), "a.b (2).txt");
        assert_eq!(free_name("notes", |n| n == "notes"), "notes (1)");
    }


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
