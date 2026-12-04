//! Is this file something a printer was sent? Names do not say much (`.bin` is a capture, a ROM or a disk image), so the
//! start of the file is looked at.
use crate::emu::detect::looks_like_petscii_text;

/// Extensions that mean printer data whatever is inside. `.prn` is the one the program itself uses.
pub const PRINTER_EXTENSIONS: [&str; 2] = ["prn", "spool"];
/// How much of a file is enough to tell.
pub const SNIFF_BYTES: u64 = 64 * 1024;

const ESC: u8 = 0x1b;

/// The starts of common files that are certainly something else.
const OTHER: [&[u8]; 22] = [
    b"PK\x03\x04", b"MZ", b"%PDF", b"%!PS", b"\x89PNG", b"\xff\xd8\xff", b"GIF8", b"RIFF", b"ID3", b"OggS", b"fLaC", b"7z\xbc\xaf", b"Rar!", b"\x1f\x8b", b"\x7fELF", b"SQLite", b"SIT!", b"StuffIt", b"<?xml", b"<!DOC", b"<html", b"\xd0\xcf\x11\xe0",
];

/// Bytes that follow ESC in the command sets of the printers we know (the line feed is the Okimate's).
const COMMANDS: &[u8] = b"@!#$%&'*-0123456789:?<>ABCDEFGHIJKLMNOPQRSTUWXYZ\\^_abcefgjklmnpqrstvwxyz{\"(.+/~V \n\x0e\x0f\x19";

/// (escapes followed by a byte some printer knows, escapes seen)
fn escapes(d: &[u8]) -> (usize, usize) {
    let (mut good, mut all) = (0, 0);
    let mut i = 0;
    while i + 1 < d.len() {
        if d[i] != ESC {
            i += 1;
            continue;
        }
        all += 1;
        let c = d[i + 1];
        // a terminal's colour codes also start ESC [, so that one needs the right letter after it
        if COMMANDS.contains(&c) || (c == b'[' && matches!(d.get(i + 2), Some(b'@' | b'K' | b'I' | b'T'))) {
            good += 1;
        }
        i += 2;
    }
    (good, all)
}

/// Commodore bitmap printing: after the graphics code come long stretches of bytes with the top bit set, and hardly
/// anything in the file is a byte such a printer has no use for.
fn commodore_graphics(d: &[u8]) -> bool {
    let Some(start) = d.iter().position(|&b| b == 0x08) else { return false };
    let usable = d.iter().filter(|&&b| b >= 0x80 || (0x20..0x7f).contains(&b) || matches!(b, 0x08 | 0x0a | 0x0c..=0x12 | 0x1a | ESC)).count();
    if usable * 100 < d.len() * 97 {
        return false;
    }
    d[start..].split(|&b| b < 0x80).any(|run| run.len() >= 24 && run.iter().any(|&b| b != run[0]))
}

/// `head` is the start of the file, `ext` its extension in lower case.
pub fn is_printer_data(head: &[u8], ext: &str) -> bool {
    if head.is_empty() || OTHER.iter().any(|m| head.starts_with(m)) {
        return false;
    }
    if PRINTER_EXTENSIONS.contains(&ext) {
        return true;
    }
    let text = head.iter().filter(|&&b| (0x20..0x7f).contains(&b) || matches!(b, b'\r' | b'\n' | b'\t' | 0x0c | 0x0e | 0x0f | 0x12 | 0x14 | ESC)).count();
    let mostly_text = text * 100 >= head.len() * 97;
    let (good, all) = escapes(head);
    if good >= 3 && good * 10 >= all * 7 {
        return true;
    }
    // plain text counts only if it is laid out for a printer: a printer command or a page break
    if mostly_text && ((good >= 1 && good == all) || head.contains(&0x0c)) {
        return true;
    }
    commodore_graphics(head) || (ext != "txt" && looks_like_petscii_text(head))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::samples::SAMPLES;
    use crate::render::dots::Rng;

    #[test]
    fn captures_are_recognised_whatever_they_are_called() {
        for (name, make) in SAMPLES.iter() {
            assert!(is_printer_data(&make(), "bin"), "{name}");
        }
        assert!(is_printer_data(b"\x1b@\x1bEHELLO\x1bF\r\n", "txt"));
        assert!(is_printer_data(b"REPORT PAGE 1\r\n\x0c", "out"));
        assert!(is_printer_data(b"anything at all", "prn"));
        // Okimate 20 colour screens: ESC P, then bitmap lines ended by ESC LF
        let mut oki = b"\x1c\x1bP\x03".to_vec();
        for _ in 0..8 {
            oki.extend([0, 3, 0xff, 0xc0].repeat(40));
            oki.extend(b"\x1b\n");
        }
        assert!(is_printer_data(&oki, "out"));
        // Commodore graphics mode, which stays on across line ends
        let mut mps = b"\x08\x00\r".to_vec();
        mps.extend([0x80, 0x80, 0xc0, 0xb0].repeat(40));
        assert!(is_printer_data(&mps, "out"));
    }

    #[test]
    fn other_files_are_not() {
        let mut r = Rng::new(5);
        for round in 0..20 {
            let noise: Vec<u8> = (0..65536).map(|_| r.next_u64() as u8).collect();
            assert!(!is_printer_data(&noise, "bin"), "noise {round}");
        }
        assert!(!is_printer_data(&[0u8; 4096], "bin"));
        assert!(!is_printer_data(&[0xff; 4096], "dat"));
        assert!(!is_printer_data(b"\0", "raw"));
        assert!(!is_printer_data(b"PK\x03\x04 a zip file", "prn"));
        assert!(!is_printer_data(b"Just some notes.\r\nNothing to do with printers.\r\n", "txt"));
        assert!(!is_printer_data(b"\x1b[0;32mok\x1b[0m built\n\x1b[31mfail\x1b[0m\n\x1b[1mdone\x1b[0m\n", "out"));
        assert!(!is_printer_data(b"", "prn"));
    }
}
