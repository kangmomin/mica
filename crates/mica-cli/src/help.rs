//! azHelp/showHelp (shell.c:21485-21875), pinned Linux build table.
use crate::text;
use std::io::{self, Write};
const HELP: &[u8] = include_bytes!("help.txt");
pub(crate) fn show(out: &mut dyn Write, pattern: Option<&[u8]>) -> io::Result<usize> {
    let mut lines = Vec::new();
    for line in HELP.split(|&c| c == b'\n') {
        if !line.is_empty() {
            lines.push(line);
        }
    }
    if pattern.is_none()
        || pattern.is_some_and(|p| {
            p.starts_with(b"0") || [b"-a".as_slice(), b"-all", b"--all"].contains(&p)
        })
    {
        let hidden = pattern.is_some_and(|p| p.starts_with(b"0"));
        let detail = pattern.is_some();
        let mut block_hidden = false;
        let mut n = 0;
        for line in &lines {
            let first = line.first().copied().unwrap_or_default();
            if first == b'.' || first == b',' {
                block_hidden = first == b',';
                if block_hidden == hidden {
                    out.write_all(b".")?;
                    out.write_all(&line[1..])?;
                    out.write_all(b"\n")?;
                    n += 1;
                }
            } else if detail && block_hidden == hidden {
                out.write_all(line)?;
                out.write_all(b"\n")?;
            }
        }
        return Ok(n);
    }
    let pattern = pattern.unwrap_or_default();
    let mut glob = vec![b'.'];
    glob.extend_from_slice(pattern);
    glob.push(b'*');
    let mut matches = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if text::strglob(&glob, line) {
            matches.push(i);
            out.write_all(line)?;
            out.write_all(b"\n")?;
        }
    }
    if !matches.is_empty() {
        if matches.len() == 1 {
            let mut j = matches[0] + 1;
            while j + 1 < lines.len() && lines[j].starts_with(b" ") {
                out.write_all(lines[j])?;
                out.write_all(b"\n")?;
                j += 1;
            }
        }
        return Ok(matches.len());
    }
    let mut like = vec![b'%'];
    like.extend_from_slice(pattern);
    like.push(b'%');
    let mut i = 0;
    let mut count = 0;
    while i < lines.len() {
        let start = i;
        i += 1;
        while i < lines.len() && lines[i].starts_with(b" ") {
            i += 1;
        }
        if lines[start].starts_with(b",") {
            continue;
        }
        if lines[start..i]
            .iter()
            .any(|line| text::strlike(&like, line, None))
        {
            for line in &lines[start..i] {
                out.write_all(line)?;
                out.write_all(b"\n")?;
            }
            count += 1;
        }
    }
    Ok(count)
}
