//! Plain POSIX tar, the one archive every system opens. Read in memory only: nothing in a pack is
//! ever extracted to disk, so its names are keys, never paths.

use anyhow::{Result, bail, ensure};

const BLOCK: usize = 512;
/// Far more than a profile has; past it a file is not a pack.
const MAX_ENTRIES: usize = 20_000;

/// One regular file of an archive.
#[derive(Debug, PartialEq)]
pub(super) struct Entry {
    pub path: String,
    pub data: Vec<u8>,
}

/// Writes `entries` as a ustar archive, each file dated `mtime`.
pub(super) fn write(entries: &[Entry], mtime: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut put = |block: [u8; BLOCK], data: &[u8]| {
        out.extend_from_slice(&block);
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(BLOCK), 0);
    };
    for entry in entries {
        let block = match split_path(&entry.path) {
            Some((prefix, name)) => header(prefix, name, entry.data.len(), mtime, b'0'),
            None => {
                // Too long for ustar: a pax record names it, and the header holds a short stand-in.
                let record = pax_record("path", &entry.path);
                put(header("", "PaxHeader", record.len(), mtime, b'x'), record.as_bytes());
                let short =
                    entry.path.char_indices().take_while(|&(at, c)| at + c.len_utf8() <= 100);
                let short = &entry.path[..short.last().map_or(0, |(at, c)| at + c.len_utf8())];
                header("", short, entry.data.len(), mtime, b'0')
            }
        };
        put(block, &entry.data);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    Ok(out)
}

/// `<length> <key>=<value>\n`, where the length counts its own digits.
fn pax_record(key: &str, value: &str) -> String {
    let base = 1 + key.len() + 1 + value.len() + 1;
    let mut length = base + 1;
    while base + length.to_string().len() != length {
        length = base + length.to_string().len();
    }
    format!("{length} {key}={value}\n")
}

fn header(prefix: &str, name: &str, size: usize, mtime: u64, kind: u8) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    block[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut block[100..108], 0o644);
    octal(&mut block[108..116], 0);
    octal(&mut block[116..124], 0);
    octal(&mut block[124..136], size as u64);
    octal(&mut block[136..148], mtime);
    block[156] = kind;
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    block[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    octal(&mut block[148..155], u64::from(sum));
    block
}

/// Ustar keeps up to 100 bytes of name and 155 of directory before it.
fn split_path(path: &str) -> Option<(&str, &str)> {
    if path.len() <= 100 {
        return Some(("", path));
    }
    let fits = path.char_indices().filter(|&(at, c)| c == '/' && at <= 155);
    let at = fits.map(|(at, _)| at).find(|&at| path.len() - at - 1 <= 100)?;
    Some((&path[..at], &path[at + 1..]))
}

/// Zero-padded octal digits, then a NUL.
fn octal(field: &mut [u8], value: u64) {
    let digits = format!("{value:0width$o}", width = field.len() - 1);
    assert_eq!(digits.len(), field.len() - 1, "a tar number fits its field");
    field[..digits.len()].copy_from_slice(digits.as_bytes());
    field[digits.len()] = 0;
}

/// The regular files of an archive, in order. Anything else a pack could hold, such as a link,
/// a device or a damaged or cut-short archive, refuses the whole of it.
pub(super) fn read(bytes: &[u8]) -> Result<Vec<Entry>> {
    ensure!(!bytes.is_empty(), "the file is empty");
    ensure!(
        !bytes.starts_with(&[0x1f, 0x8b]),
        "the file is gzip-compressed: unzip it to a .tar first"
    );
    ensure!(!bytes.starts_with(b"PK\x03\x04"), "the file is a zip archive; a pack is a .tar");
    let mut entries = Vec::new();
    let mut at = 0;
    let mut long_name: Option<String> = None;
    loop {
        let block = bytes.get(at..at + BLOCK).ok_or_else(cut_short)?;
        if block.iter().all(|&b| b == 0) {
            return Ok(entries);
        }
        ensure!(entries.len() < MAX_ENTRIES, "the pack holds more than {MAX_ENTRIES} files");
        check_header(block)?;
        let size = number(&block[124..136])?;
        let start = at + BLOCK;
        let end =
            start.checked_add(size).filter(|&end| end <= bytes.len()).ok_or_else(cut_short)?;
        let data = &bytes[start..end];
        at = start + size.next_multiple_of(BLOCK);
        let kind = block[156];
        match kind {
            b'0' | 0 | b'7' => {
                let path = match long_name.take() {
                    Some(path) => path,
                    None => header_path(block)?,
                };
                entries.push(Entry { path, data: data.to_vec() });
            }
            b'5' => long_name = None,
            b'g' => {}
            b'x' => long_name = pax_path(data)?.or(long_name),
            b'L' => long_name = Some(text(data.split(|&b| b == 0).next().unwrap_or_default())?),
            b'1' | b'2' => {
                bail!("the pack holds a link, `{}`: a pack holds files only", header_path(block)?)
            }
            other => bail!(
                "the pack holds `{}`, which is not a plain file (type `{}`)",
                header_path(block)?,
                char::from(other).escape_default()
            ),
        }
    }
}

fn cut_short() -> anyhow::Error {
    anyhow::anyhow!("the pack is cut short: download or copy it again")
}

fn check_header(block: &[u8]) -> Result<()> {
    let magic = &block[257..263];
    ensure!(
        magic == b"ustar\0" || magic == b"ustar ",
        "the file is not a tar archive, or it is damaged"
    );
    let stated = number(&block[148..156])?;
    let sum: usize = block
        .iter()
        .enumerate()
        .map(|(at, &b)| if (148..156).contains(&at) { usize::from(b' ') } else { usize::from(b) })
        .sum();
    ensure!(stated == sum, "the pack is damaged: a header does not add up");
    Ok(())
}

/// An octal field. The base-256 form only ever states sizes far beyond a pack.
fn number(field: &[u8]) -> Result<usize> {
    ensure!(
        field.first().is_none_or(|&b| b & 0x80 == 0),
        "the pack holds a file too large to read"
    );
    let digits = field.iter().copied().filter(|&b| b != 0 && b != b' ');
    let mut value: usize = 0;
    for digit in digits {
        ensure!((b'0'..=b'7').contains(&digit), "the pack is damaged: a header has a bad number");
        value = value
            .checked_mul(8)
            .and_then(|v| v.checked_add(usize::from(digit - b'0')))
            .ok_or_else(|| anyhow::anyhow!("the pack holds a file too large to read"))?;
    }
    Ok(value)
}

fn header_path(block: &[u8]) -> Result<String> {
    let field = |range: std::ops::Range<usize>| {
        let raw = &block[range];
        text(&raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())])
    };
    let name = field(0..100)?;
    // Only POSIX ustar has a prefix there; GNU tar keeps times in the same bytes.
    let prefix = if &block[257..263] == b"ustar\0" { field(345..500)? } else { String::new() };
    Ok(if prefix.is_empty() { name } else { format!("{prefix}/{name}") })
}

/// The `path` record of a pax header, which names the next file.
fn pax_path(data: &[u8]) -> Result<Option<String>> {
    let mut rest = data;
    let mut path = None;
    while !rest.is_empty() {
        let space = rest.iter().position(|&b| b == b' ').ok_or_else(damaged_pax)?;
        let length: usize = text(&rest[..space])?.parse().map_err(|_| damaged_pax())?;
        ensure!(length > space + 1 && length <= rest.len(), damaged_pax());
        let record = &rest[space + 1..length];
        let record = record.strip_suffix(b"\n").ok_or_else(damaged_pax)?;
        if let Some(value) = record.strip_prefix(b"path=") {
            path = Some(text(value)?);
        }
        rest = &rest[length..];
    }
    Ok(path)
}

fn damaged_pax() -> anyhow::Error {
    anyhow::anyhow!("the pack is damaged: an extended header cannot be read")
}

fn text(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec())
        .map_err(|_| anyhow::anyhow!("the pack names a file in something other than UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, data: &str) -> Entry {
        Entry { path: path.into(), data: data.as_bytes().to_vec() }
    }

    #[test]
    fn what_is_written_reads_back() {
        let long = format!("pack/profile/repos/{}.md", "r".repeat(120));
        let longer = format!("pack/profile/repos/{}.md", "ü".repeat(150));
        let entries = vec![
            entry("pack/pack.json", "{}\n"),
            entry(&long, "# Long\n"),
            entry(&longer, "x"),
            entry("e", ""),
        ];
        let bytes = write(&entries, 1_766_000_000).unwrap();
        assert_eq!(bytes.len() % BLOCK, 0);
        assert_eq!(read(&bytes).unwrap(), entries);
    }

    #[test]
    fn a_damaged_or_cut_archive_is_refused_with_a_reason() {
        let bytes = write(&[entry("a.md", "hello\n")], 0).unwrap();
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (Vec::new(), "empty"),
            (bytes[..BLOCK + 3].to_vec(), "cut short"),
            (bytes[..2 * BLOCK].to_vec(), "cut short"),
            (
                {
                    let mut b = bytes.clone();
                    b[0] = b'b';
                    b
                },
                "does not add up",
            ),
            (
                {
                    let mut b = bytes.clone();
                    b[257] = b'x';
                    b
                },
                "not a tar",
            ),
            (vec![0x1f, 0x8b, 8, 0], "gzip"),
            (b"PK\x03\x04rest".to_vec(), "zip"),
            (b"just some text".to_vec(), "cut short"),
        ];
        for (bytes, why) in cases {
            let err = read(&bytes).unwrap_err().to_string();
            assert!(err.contains(why), "{why}: {err}");
        }
    }

    #[test]
    fn links_and_devices_are_refused_and_long_names_are_read() {
        let link = header("", "evil", 0, 0, b'2');
        let mut bytes = link.to_vec();
        bytes.resize(bytes.len() + 2 * BLOCK, 0);
        assert!(read(&bytes).unwrap_err().to_string().contains("link"));

        let name = "x/".repeat(80) + "file.md";
        let record = pax_record("path", &name);
        assert_eq!(record.split(' ').next().unwrap().parse::<usize>().unwrap(), record.len());
        let mut pax = header("", "PaxHeader", record.len(), 0, b'x').to_vec();
        pax.extend(record.as_bytes());
        pax.resize(pax.len().next_multiple_of(BLOCK), 0);
        pax.extend(write(&[entry("short", "body")], 0).unwrap());
        assert_eq!(read(&pax).unwrap(), vec![entry(&name, "body")]);
    }
}
