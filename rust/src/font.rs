//! A font whose letter widths carry data. The other side is `Data.lua`.

#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u16(&mut self, values: &[u16]) -> &mut Self {
        values.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
        self
    }
    fn u32(&mut self, values: &[u32]) -> &mut Self {
        values.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
        self
    }
    fn raw(&mut self, values: &[u8]) -> &mut Self {
        self.0.extend(values);
        self
    }
}

fn sum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, four| {
        let mut word = [0u8; 4];
        word[..four.len()].copy_from_slice(four);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// Letters from U+E000 on: the first two show the widths of 0 and 255, then follows one byte per letter.
/// The outlines are small boxes. Nobody has tested whether WoW takes letters without an outline.
pub fn build(data: &[u8]) -> Vec<u8> {
    // Outline: number of contours, bounds, last point, no instructions, then the points
    const SMALL: [u8; 23] = [0, 1, 0, 50, 0, 0, 0, 90, 2, 188, 0, 3, 0, 0, 0x33, 0x11, 0x33, 0x11, 50, 40, 2, 188, 0xFD];
    const WIDE: [u8; 25] = [0, 1, 0, 50, 0, 0, 1, 194, 2, 188, 0, 3, 0, 0, 0x33, 0x11, 0x21, 0x11, 50, 1, 144, 2, 188, 0xFD, 0x44];
    let small = [&SMALL[..], &[0x44]].concat();

    let width = |byte: u8| 100 + 100 * byte as u16;
    let letters: Vec<u16> = [0, 255].iter().chain(data).map(|b| width(*b)).collect();
    let count = letters.len() + 3;
    let last = 0xE000 + letters.len() as u16 - 1;

    // Short addresses count in steps of two, so the wide outline gets one more byte.
    let long = count * small.len() + 2 >= 0x20000;
    let wide = [&WIDE[..], if long { &[] } else { &[0] }].concat();
    let (mut glyf, mut places) = (Vec::new(), vec![0u32]);
    for i in 0..count {
        glyf.extend(if i == 2 { &wide } else { &small });
        places.push(glyf.len() as u32);
    }
    let mut loca = Bytes::default();
    places.iter().for_each(|p| {
        if long {
            loca.u32(&[*p]);
        } else {
            loca.u16(&[(*p / 2) as u16]);
        }
    });

    // Equal widths at the end are written once, after that only the space on the left follows.
    let advances: Vec<u16> = [500, 250, 500].into_iter().chain(letters).collect();
    let mut metrics = count;
    while metrics > 1 && advances[metrics - 2] == advances[count - 1] {
        metrics -= 1;
    }
    let mut hmtx = Bytes::default();
    advances.iter().enumerate().for_each(|(i, w)| {
        if i < metrics {
            hmtx.u16(&[*w]);
        }
        hmtx.u16(&[50]);
    });

    let (up, down) = (800u16, (-200i16) as u16);
    let widest = *advances.iter().max().unwrap();
    let mut head = Bytes::default();
    head.u32(&[0x10000, 0x10000, 0, 0x5F0F3CF5]).u16(&[3, 1000]).u32(&[0; 4]);
    head.u16(&[50, 0, 450, 700, 0, 3, 2, long as u16, 0]);
    let mut hhea = Bytes::default();
    let right = advances.iter().enumerate().map(|(i, w)| *w as i32 - if i == 2 { 450 } else { 90 }).min().unwrap() as i16;
    hhea.u32(&[0x10000]).u16(&[up, down, 0, widest, 50, right as u16, 450, 1, 0, 0, 0, 0, 0, 0, 0, metrics as u16]);
    let mut maxp = Bytes::default();
    maxp.u32(&[0x10000]).u16(&[count as u16, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut os2 = Bytes::default();
    os2.u16(&[3, 500, 400, 5, 4]).u16(&[0; 11]).raw(&[0; 10]).u32(&[1, 1 << 28, 0, 0]).raw(b"????"); // Latin and private letters
    os2.u16(&[0, 32, last, up, down, 0, up, 200]).u32(&[0, 0]).u16(&[0, 0, 0, 32, 0]);
    let mut cmap = Bytes::default();
    cmap.u16(&[0, 2, 0, 3]).u32(&[20]).u16(&[3, 1]).u32(&[20]);
    // Four ranges: space, T, our letters, end
    cmap.u16(&[4, 48, 0, 8, 8, 2, 0, 32, 84, last, 0xFFFF, 0, 32, 84, 0xE000, 0xFFFF]);
    cmap.u16(&[1u16.wrapping_sub(32), 2u16.wrapping_sub(84), 3u16.wrapping_sub(0xE000), 1, 0, 0, 0, 0]);
    let (family, style) = ("GnomeLink", "Regular");
    let mut name = Bytes::default();
    name.u16(&[0, 4, 54]);
    name.u16(&[1, 0, 0, 1, 9, 0]).u16(&[1, 0, 0, 2, 7, 9]);
    name.u16(&[3, 1, 0x409, 1, 18, 16]).u16(&[3, 1, 0x409, 2, 14, 34]);
    name.raw(family.as_bytes()).raw(style.as_bytes());
    family.encode_utf16().chain(style.encode_utf16()).for_each(|c| {
        name.u16(&[c]);
    });
    let mut post = Bytes::default();
    post.u32(&[0x30000, 0, 0, 0, 0, 0, 0, 0]);

    let tables: [(&[u8; 4], Vec<u8>); 10] = [
        (b"head", head.0), (b"hhea", hhea.0), (b"maxp", maxp.0), (b"OS/2", os2.0), (b"hmtx", hmtx.0),
        (b"cmap", cmap.0), (b"loca", loca.0), (b"glyf", glyf), (b"name", name.0), (b"post", post.0),
    ];
    let mut place = 12 + 16 * tables.len();
    let mut entries = Vec::new();
    let mut body = Vec::new();
    for (tag, table) in &tables {
        let mut entry = Bytes::default();
        entry.raw(*tag).u32(&[sum(table), place as u32, table.len() as u32]);
        entries.push(entry.0);
        body.extend(table);
        body.resize(body.len().next_multiple_of(4), 0);
        place += table.len().next_multiple_of(4);
    }
    entries.sort();
    let mut out = Bytes::default();
    out.u32(&[0x10000]).u16(&[10, 128, 3, 32]);
    entries.iter().for_each(|entry| {
        out.raw(entry);
    });
    let mut out = out.0;
    out.extend(body);
    let adjust = 0xB1B0AFBAu32.wrapping_sub(sum(&out));
    out[172 + 8..172 + 12].copy_from_slice(&adjust.to_be_bytes()); // head comes first
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_valid_checksums_and_tables() {
        for size in [800, 5520] {
            let font = build(&vec![7; size]);
            assert_eq!(sum(&font), 0xB1B0AFBA);
            let names: Vec<&[u8]> = (0..10).map(|i| &font[12 + i * 16..16 + i * 16]).collect();
            assert_eq!(names, [&b"OS/2"[..], b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"name", b"post"]);
        }
    }
}
