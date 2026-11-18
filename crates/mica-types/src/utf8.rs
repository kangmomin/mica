//! SQLite's deliberately permissive UTF-8 handling (sqlite3.c:34149).
pub(crate) fn read(bytes: &[u8], pos: &mut usize) -> u32 {
    let Some(&first) = bytes.get(*pos) else {
        return 0;
    };
    *pos += 1;
    let mut c = u32::from(first);
    if first >= 0xc0 {
        c = match first {
            0xc0..=0xdf => c & 31,
            0xe0..=0xef => c & 15,
            0xf0..=0xf7 => c & 7,
            0xf8..=0xfb => c & 3,
            0xfc..=0xfd => c & 1,
            _ => 0,
        };
        while let Some(&b) = bytes.get(*pos) {
            if b & 0xc0 != 0x80 {
                break;
            }
            c = c.wrapping_shl(6).wrapping_add(u32::from(b & 63));
            *pos += 1;
        }
        if c < 0x80 || c & 0xfffff800 == 0xd800 || c & 0xfffffffe == 0xfffe {
            c = 0xfffd;
        }
    }
    c
}

pub(crate) fn chars(bytes: &[u8]) -> Vec<u32> {
    let mut p = 0;
    let mut out = Vec::new();
    while p < bytes.len() {
        let c = read(bytes, &mut p);
        if c == 0 {
            break;
        }
        out.push(c);
    }
    out
}

pub(crate) fn boundaries(bytes: &[u8], stop_nul: bool) -> Vec<usize> {
    let mut result = vec![0];
    let mut p = 0;
    while let Some(&c) = bytes.get(p) {
        if c == 0 && stop_nul {
            break;
        }
        p += 1;
        if c >= 0xc0 {
            while bytes.get(p).is_some_and(|b| b & 0xc0 == 0x80) {
                p += 1;
            }
        }
        result.push(p);
    }
    result
}

pub(crate) fn encode(c: u32, out: &mut Vec<u8>) {
    if c < 0x80 {
        out.push(c as u8);
    } else if c < 0x800 {
        out.extend_from_slice(&[0xc0 | (c >> 6) as u8, 0x80 | (c & 63) as u8]);
    } else if c < 0x10000 {
        out.extend_from_slice(&[
            0xe0 | (c >> 12) as u8,
            0x80 | ((c >> 6) & 63) as u8,
            0x80 | (c & 63) as u8,
        ]);
    } else {
        out.extend_from_slice(&[
            0xf0 | (c >> 18) as u8,
            0x80 | ((c >> 12) & 63) as u8,
            0x80 | ((c >> 6) & 63) as u8,
            0x80 | (c & 63) as u8,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sqlite_permissive_decoding_and_nuls() {
        assert_eq!(
            chars(b"\x80\xc0\xaf\xed\xa0\x80"),
            vec![0x80, 0xfffd, 0xfffd]
        );
        assert_eq!(boundaries(b"a\0b", true), vec![0, 1]);
        assert_eq!(boundaries(b"a\0b", false), vec![0, 1, 2, 3]);
        let mut encoded = Vec::new();
        encode(0xd800, &mut encoded);
        assert_eq!(encoded, b"\xed\xa0\x80");
    }
}
