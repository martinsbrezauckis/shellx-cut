//! Names Windows reserves for devices.
//!
//! A recording folder can come from any system, so a journal may name a file
//! `CON`, `NUL.mp4` or `COM1.wav`. On Windows opening such a name reaches the
//! device, not a file in the folder. Every journal-named file is refused on
//! every system when any of its steps is one of these names; one function
//! decides, so the lexical check and the per-step checks on disk cannot drift.

/// `true` for a name Windows treats as a device: `CON PRN AUX NUL COM0-9
/// LPT0-9 CONIN$ CONOUT$` (also with the superscript digits), in any case, with
/// any extension, and with trailing spaces or dots (`NUL .mp4`, `CON.`).
pub fn is_windows_device_name(name: &str) -> bool {
    // The reserved word ends at the first dot; spaces before that dot (or at
    // the end of the name) are dropped by Windows.
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let mut chars = upper.chars();
    let family = [chars.next(), chars.next(), chars.next()];
    let digit = chars.next();
    chars.next().is_none()
        && matches!(
            family,
            [Some('C'), Some('O'), Some('M')] | [Some('L'), Some('P'), Some('T')]
        )
        && digit.is_some_and(|digit| digit.is_ascii_digit() || matches!(digit, '¹' | '²' | '³'))
}

#[cfg(test)]
mod tests {
    use super::is_windows_device_name;

    #[test]
    fn reserved_names_are_refused_in_every_spelling() {
        for name in [
            "CON",
            "con",
            "Prn",
            "AUX",
            "NUL",
            "NUL.mp4",
            "nul.tar.gz",
            "COM1",
            "com9.wav",
            "COM0",
            "LPT1",
            "lpt9.txt",
            "CON.",
            "CON ",
            "NUL .mp4",
            "CONIN$",
            "CONOUT$.x",
            "COM¹",
            "LPT³.mp4",
        ] {
            assert!(is_windows_device_name(name), "{name}");
        }
    }

    #[test]
    fn ordinary_names_are_kept() {
        for name in [
            "part-000000.mp4",
            "screen",
            "console.mp4",
            "COM10.wav",
            "COM.wav",
            "LPT.txt",
            "auxiliary",
            "nul-1.mp4",
            "xCON",
            "",
            ".con",
        ] {
            assert!(!is_windows_device_name(name), "{name}");
        }
    }
}
