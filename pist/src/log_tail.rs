//! Shared CLI/MCP tail of a recorded Pist log. Seek backwards from one captured
//! file extent; do not materialize or rescan earlier lines once N matches exist.
use std::io::{self, Read, Seek, SeekFrom};

pub const MAX_LINES: usize = 10_000;
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_GREP_BYTES: usize = 4096;
const BLOCK_BYTES: usize = 64 * 1024;

pub fn validate(lines: usize, grep: Option<&str>) -> io::Result<()> {
    if lines > MAX_LINES {
        return Err(io::Error::other(format!(
            "En fazla {MAX_LINES} log satırı istenebilir"
        )));
    }
    if grep.is_some_and(|g| g.len() > MAX_GREP_BYTES) {
        return Err(io::Error::other("Log arama metni çok uzun"));
    }
    Ok(())
}

/// One budget across every service, not a fresh budget for each log file. Error
/// rather than returning an unlabeled partial list through any entry point.
#[derive(Default)]
pub struct Budget {
    lines: usize,
    bytes: usize,
}

impl Budget {
    fn add(&mut self, bytes: usize) -> io::Result<()> {
        // Account for the separator emitted by the CLI in addition to line bytes.
        self.lines = self.lines.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes.saturating_add(1));
        if self.lines > MAX_LINES || self.bytes > MAX_RESULT_BYTES {
            return Err(io::Error::other(
                "Log sonuç sınırı aşıldı (10.000 satır veya 4 MiB); --service, --grep veya -n ile daraltın",
            ));
        }
        Ok(())
    }
}

fn line_limit() -> io::Error {
    io::Error::other(
        "Log satırı 1 MiB sınırını aştı; yanlış veya sessizce kesilmiş sonuç döndürülmedi",
    )
}

fn append_reversed(carry: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    if carry.len().saturating_add(bytes.len()) > MAX_LINE_BYTES {
        return Err(line_limit());
    }
    carry.extend(bytes.iter().rev());
    Ok(())
}

fn consider(
    bytes: &[u8],
    service: &str,
    grep: Option<&str>,
    budget: &mut Budget,
    out: &mut Vec<String>,
) -> io::Result<()> {
    if bytes.len() > MAX_LINE_BYTES {
        return Err(line_limit());
    }
    // Keep legacy semantics: lossy UTF-8, CR stripped at end of line, literal
    // case-sensitive grep BEFORE redacting the returned log text.
    let text = String::from_utf8_lossy(bytes);
    let line = text.trim_end_matches('\r');
    if grep.is_none_or(|needle| line.contains(needle)) {
        let redacted = crate::logs::redact(line);
        budget.add(
            service
                .len()
                .saturating_add(3)
                .saturating_add(redacted.len()),
        )?;
        out.push(format!("[{service}] {redacted}"));
    }
    Ok(())
}

/// Last N matching lines in original chronological order. For regular files,
/// append after opening is excluded by the captured EOF; truncation during a
/// read fails loudly. The caller owns the file; this performs no writes.
pub fn read(
    mut reader: impl Read + Seek,
    service: &str,
    grep: Option<&str>,
    lines: usize,
    budget: &mut Budget,
) -> io::Result<Vec<String>> {
    validate(lines, grep)?;
    let mut out = Vec::new();
    if lines == 0 {
        return Ok(out);
    }
    let end = reader.seek(SeekFrom::End(0))?;
    if end == 0 {
        return Ok(out);
    }
    let mut pos = end;
    let mut block = vec![0u8; BLOCK_BYTES];
    // A line spanning blocks is accumulated in reverse byte order. Lines
    // contained in a block are borrowed directly, no per-line allocation
    // unless they match (or require UTF-8 replacement).
    let mut carry = Vec::new();
    while pos > 0 {
        let start = pos.saturating_sub(BLOCK_BYTES as u64);
        let len = (pos - start) as usize;
        reader.seek(SeekFrom::Start(start))?;
        if let Err(err) = reader.read_exact(&mut block[..len]) {
            return Err(if err.kind() == io::ErrorKind::UnexpectedEof {
                io::Error::other("Log dosyası okunurken kısaldı; yeniden deneyin")
            } else {
                err
            });
        }
        // For valid UTF-8 blocks a negative whole-block literal search proves
        // that none of the complete lines inside may match. Avoid decoding and
        // visiting each of those lines on sparse/absent grep. Invalid UTF-8
        // falls back to per-line lossy decoding, and the line crossing a block
        // boundary is always reconstructed and checked, even on this fast path.
        let no_internal_match = grep.is_some_and(|needle| {
            !needle.is_empty()
                && std::str::from_utf8(&block[..len]).is_ok_and(|text| !text.contains(needle))
        });
        let mut upto = len;
        while let Some(newline) = block[..upto].iter().rposition(|b| *b == b'\n') {
            let part = &block[newline + 1..upto];
            // Like BufRead::split, a terminal newline is a terminator, not
            // an extra empty line. Internal blank lines still count.
            if start + newline as u64 != end - 1 {
                if carry.is_empty() {
                    if !no_internal_match {
                        consider(part, service, grep, budget, &mut out)?;
                    }
                } else {
                    append_reversed(&mut carry, part)?;
                    carry.reverse();
                    consider(&carry, service, grep, budget, &mut out)?;
                    carry.clear();
                }
                if out.len() == lines {
                    out.reverse();
                    return Ok(out);
                }
            }
            upto = newline;
            if no_internal_match {
                // Remaining internal lines fit in one block (64 KiB), so
                // cannot exceed the 1 MiB per-line limit either. Retain only
                // the first line fragment for the next earlier block.
                upto = block[..upto]
                    .iter()
                    .position(|b| *b == b'\n')
                    .unwrap_or(upto);
                break;
            }
        }
        append_reversed(&mut carry, &block[..upto])?;
        pos = start;
    }
    // The first line may be empty (a file beginning with '\n').
    carry.reverse();
    consider(&carry, service, grep, budget, &mut out)?;
    out.reverse();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Cursor};

    fn reference(data: &[u8], grep: Option<&str>, lines: usize) -> Vec<String> {
        let all: Vec<String> = BufReader::new(data)
            .split(b'\n')
            .map(|r| {
                let bytes = r.unwrap();
                String::from_utf8_lossy(&bytes)
                    .trim_end_matches('\r')
                    .to_string()
            })
            .filter(|line| grep.is_none_or(|g| line.contains(g)))
            .collect();
        all[all.len().saturating_sub(lines)..]
            .iter()
            .map(|line| format!("[svc] {}", crate::logs::redact(line)))
            .collect()
    }

    #[test]
    fn exact_legacy_semantics_across_boundaries() {
        for data in [
            Vec::new(),
            b"\n".to_vec(),
            b"\n\n".to_vec(),
            b"a".to_vec(),
            b"a\n".to_vec(),
            b"a\n\nb\r\n\xff\r\r\npassword=synthetic-secret\n".to_vec(),
            [
                b"prefix\n",
                vec![b'x'; BLOCK_BYTES + 113].as_slice(),
                b"\nfinal",
            ]
            .concat(),
            [vec![b'a'; BLOCK_BYTES - 1].as_slice(), b"\n\nalpha\n"].concat(),
            [b"first\n", vec![b'x'; BLOCK_BYTES - 6].as_slice(), b"\n"].concat(),
            // Captured EOF makes the block boundary split the two UTF-8 bytes.
            [
                b"start",
                "é".as_bytes(),
                vec![b'x'; BLOCK_BYTES - 1].as_slice(),
            ]
            .concat(),
        ] {
            for lines in [0, 1, 2, 20] {
                for grep in [
                    None,
                    Some(""),
                    Some("a"),
                    Some("\u{fffd}"),
                    Some("é"),
                    Some("synthetic-secret"),
                    Some("absent"),
                ] {
                    let expected = reference(&data, grep, lines);
                    assert_eq!(
                        read(
                            Cursor::new(&data),
                            "svc",
                            grep,
                            lines,
                            &mut Budget::default()
                        )
                        .unwrap(),
                        expected,
                        "len={}, lines={lines}, grep={grep:?}",
                        data.len()
                    );
                }
            }
        }
    }

    struct Counting {
        cursor: Cursor<Vec<u8>>,
        bytes: usize,
    }
    impl Read for Counting {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            let n = self.cursor.read(b)?;
            self.bytes += n;
            Ok(n)
        }
    }
    impl Seek for Counting {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            self.cursor.seek(p)
        }
    }

    #[test]
    fn stops_after_last_matches_and_absent_filter_stays_exact() {
        let data = b"synthetic nonmatching log line\n".repeat(100_000);
        let mut reader = Counting {
            cursor: Cursor::new(data),
            bytes: 0,
        };
        reader
            .cursor
            .get_mut()
            .extend_from_slice(b"match-one\nignore\nmatch-two\n");
        let out = read(
            &mut reader,
            "svc",
            Some("match-"),
            2,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(out, ["[svc] match-one", "[svc] match-two"]);
        assert!(reader.bytes <= BLOCK_BYTES, "read {} bytes", reader.bytes);
        reader.bytes = 0;
        let out = read(
            &mut reader,
            "svc",
            Some("NOT-PRESENT"),
            10,
            &mut Budget::default(),
        )
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(reader.bytes, reader.cursor.get_ref().len());
    }

    #[test]
    fn negative_chunk_search_does_not_skip_cross_boundary_matches() {
        let data = [
            b"pre\nMATCH-".as_slice(),
            b"BOUNDARY",
            vec![b'x'; BLOCK_BYTES - 8 - 6].as_slice(),
            b"\nlast\n",
        ]
        .concat();
        assert_eq!(data.len() - BLOCK_BYTES, b"pre\nMATCH-".len());
        let expected = reference(&data, Some("MATCH-BOUNDARY"), 1);
        assert_eq!(expected.len(), 1);
        assert_eq!(
            read(
                Cursor::new(data),
                "svc",
                Some("MATCH-BOUNDARY"),
                1,
                &mut Budget::default()
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn shortened_file_is_an_explicit_read_error() {
        struct CoherentUntilTruncated(Cursor<Vec<u8>>);
        impl Seek for CoherentUntilTruncated {
            fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
                let pos = self.0.seek(position)?;
                if matches!(position, SeekFrom::End(0)) {
                    self.0.get_mut().truncate(1);
                }
                Ok(pos)
            }
        }
        impl Read for CoherentUntilTruncated {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0.read(bytes)
            }
        }
        let source = CoherentUntilTruncated(Cursor::new(b"first\nlast\n".to_vec()));
        let err = read(source, "svc", None, 1, &mut Budget::default()).unwrap_err();
        assert!(err.to_string().contains("kısaldı"));
    }

    #[test]
    fn rejects_oversized_line_and_aggregate_budget_without_partial_success() {
        let overlong = vec![b'x'; MAX_LINE_BYTES + 1];
        let err = read(
            Cursor::new(&overlong),
            "svc",
            None,
            1,
            &mut Budget::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("1 MiB"));
        // A negative grep over blocks cannot disguise an oversized cross-block line.
        assert!(read(
            Cursor::new(&overlong),
            "svc",
            Some("NOT-PRESENT"),
            1,
            &mut Budget::default()
        )
        .is_err());
        let mut with_tail = overlong;
        with_tail.extend_from_slice(b"\nlast\n");
        assert_eq!(
            read(
                Cursor::new(with_tail),
                "svc",
                None,
                1,
                &mut Budget::default()
            )
            .unwrap(),
            ["[svc] last"]
        ); // No need to read/validate an irrelevant earlier line.
        let mut budget = Budget {
            lines: MAX_LINES,
            bytes: 0,
        };
        assert!(read(Cursor::new(b"a"), "svc", None, 1, &mut budget).is_err());
        let mut budget = Budget {
            lines: 0,
            bytes: MAX_RESULT_BYTES,
        };
        assert!(read(Cursor::new(b"a"), "svc", None, 1, &mut budget).is_err());
        assert!(validate(MAX_LINES + 1, None).is_err());
        assert!(validate(1, Some(&"x".repeat(MAX_GREP_BYTES + 1))).is_err());
    }
}
