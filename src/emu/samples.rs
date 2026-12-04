//! Synthetic raw printer streams, so the app can be tried without any capture files.

const ESC: u8 = 0x1b;

fn esc(o: &mut Vec<u8>, tail: &[u8]) {
    o.push(ESC);
    o.extend_from_slice(tail);
}

pub fn epson_text() -> Vec<u8> {
    let mut o = Vec::new();
    esc(&mut o, b"@");
    esc(&mut o, b"E");
    o.extend_from_slice(b"  RETRO IMPACT  -  EPSON FX-80 SAMPLE");
    esc(&mut o, b"F");
    o.extend_from_slice(b"\r\n\r\nThe quick brown fox jumps over the lazy dog. 0123456789\r\n");
    esc(&mut o, b"4");
    o.extend_from_slice(b"Italic text, ");
    esc(&mut o, b"5");
    esc(&mut o, b"-1");
    o.extend_from_slice(b"underlined, ");
    esc(&mut o, b"-0");
    esc(&mut o, b"G");
    o.extend_from_slice(b"double-strike");
    esc(&mut o, b"H");
    o.extend_from_slice(b", ");
    esc(&mut o, b"M");
    o.extend_from_slice(b"elite pitch");
    esc(&mut o, b"P");
    o.extend_from_slice(b"\r\n\x0eDouble wide\x14  normal  \x0fcondensed text is quite a bit smaller than normal text\x12\r\n\r\n");
    esc(&mut o, b"x1");
    esc(&mut o, b"k\x00");
    o.extend_from_slice(b"Near letter quality (Roman): Pack my box with five dozen liquor jugs.\r\n");
    esc(&mut o, b"k\x01");
    o.extend_from_slice(b"Near letter quality (Sans): Sphinx of black quartz, judge my vow.\r\n");
    esc(&mut o, b"x0");
    o.extend_from_slice(b"\r\n");
    esc(&mut o, b"S\x00");
    o.extend_from_slice(b"E=mc");
    esc(&mut o, b"S\x00");
    o.extend_from_slice(b"2");
    esc(&mut o, b"T");
    o.extend_from_slice(b"  H");
    esc(&mut o, b"S\x01");
    o.extend_from_slice(b"2");
    esc(&mut o, b"T");
    o.extend_from_slice(b"O\r\n\r\n");
    for i in 1..25u32 {
        let name = format!("Line item number {i}");
        o.extend_from_slice(format!("{i:3}  {name:<20} {:8.2}\r\n", i as f64 * 13.37).as_bytes());
    }
    // graphics: a sine wave with ESC K and a ramp with ESC L
    let wave: Vec<u8> = (0..240).map(|x| 1u8 << (3.5 + 3.4 * (x as f64 / 9.0).sin()) as u32).collect();
    o.extend_from_slice(b"\r\n");
    esc(&mut o, b"K");
    o.extend_from_slice(&(wave.len() as u16).to_le_bytes());
    o.extend_from_slice(&wave);
    o.extend_from_slice(b"\r\n");
    let ramp: Vec<u8> = (0..480u32).map(|x| (((1u32 << (1 + x / 60)) - 1) & 255) as u8).collect();
    esc(&mut o, b"L");
    o.extend_from_slice(&(ramp.len() as u16).to_le_bytes());
    o.extend_from_slice(&ramp);
    o.extend_from_slice(b"\r\n\x0c");
    esc(&mut o, b"E");
    o.extend_from_slice(b"Page two");
    esc(&mut o, b"F");
    o.extend_from_slice(b"\r\n");
    o
}

pub fn imagewriter() -> Vec<u8> {
    let mut o = Vec::new();
    esc(&mut o, b"A");
    esc(&mut o, b"N");
    o.extend_from_slice(b"Apple ImageWriter II sample\r\nThe quick brown fox jumps over the lazy dog.\r\n");
    esc(&mut o, b"!");
    o.extend_from_slice(b"Bold ");
    esc(&mut o, b"\"");
    esc(&mut o, b"X");
    o.extend_from_slice(b"underlined");
    esc(&mut o, b"Y");
    o.push(b' ');
    esc(&mut o, b"E");
    o.extend_from_slice(b"elite pitch ");
    esc(&mut o, b"q");
    o.extend_from_slice(b"semi-condensed");
    esc(&mut o, b"N");
    o.extend_from_slice(b"\r\n");
    esc(&mut o, b"a2");
    o.extend_from_slice(b"Near letter quality text, as set by the Macintosh driver.\r\n");
    esc(&mut o, b"a0");
    o.extend_from_slice(b"\r\n");
    esc(&mut o, b"T16");
    for band in 0..3 {
        let cols: Vec<u8> = (0..320).map(|x| 1u8 << (3.5 + 3.4 * ((x + band * 40) as f64 / 13.0).sin()) as u32).collect();
        esc(&mut o, format!("G{:04}", cols.len()).as_bytes());
        o.extend_from_slice(&cols);
        o.extend_from_slice(b"\r\n");
    }
    o
}

pub fn commodore_mps() -> Vec<u8> {
    let mut o = b"COMMODORE MPS-803 SAMPLE\r\nTHE QUICK BROWN FOX JUMPS OVER THE LAZY DOG. 0123456789\r\n\x0eDOUBLE WIDTH\x0f\r\n\x08".to_vec();
    o.extend((0..240).map(|x| 0x80u8 | (1u8 << (3.0 + 2.9 * (x as f64 / 7.0).sin()) as u32)));
    o.extend_from_slice(b"\r\n");
    o
}

pub static SAMPLES: [(&str, fn() -> Vec<u8>); 3] =
    [("Epson ESC/P text + graphics", epson_text), ("Apple ImageWriter II", imagewriter), ("Commodore MPS (ASCII)", commodore_mps)];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::emulate::emulate;
    use crate::emu::model::EmuOptions;

    #[test]
    fn samples_print_something() {
        for (name, make) in SAMPLES {
            let doc = emulate(&make(), &EmuOptions::default());
            assert!(doc.pages.iter().map(|p| p.n_dots()).sum::<usize>() > 500, "{name}");
        }
    }
}
