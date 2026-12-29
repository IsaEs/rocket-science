//! `.vmoptions` modeli (`ui/vmoptions.js` ile aynı kurallar): her dolu, yorum olmayan satır tek JVM
//! argümanıdır. Boşluktan bölünmez, tırnak açılmaz, sıra değişmez, tekrarlar silinmez.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Blank,
    Comment,
    Memory,
    Property,
    Toggle,
    Xx,
    Raw,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub raw: String,
    pub eol: String,
    pub leading: String,
    pub trailing: String,
    pub changed: bool,
    pub kind: Kind,
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct Model {
    pub rows: Vec<Row>,
    pub eol: String,
}

pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn memory(value: &str) -> Option<(String, String)> {
    let key = ["-Xms", "-Xmx", "-Xss"]
        .into_iter()
        .find(|k| value.starts_with(k))?;
    let rest = &value[key.len()..];
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let tail = &rest[digits..];
    (digits > 0 && (tail.is_empty() || (tail.len() == 1 && "kKmMgGtT".contains(tail))))
        .then(|| (key.to_owned(), rest.to_owned()))
}

fn no_space(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(char::is_whitespace)
}

fn classify(raw: &str, eol: &str) -> Row {
    let value = raw.trim();
    let leading: String = raw.chars().take_while(|c| c.is_whitespace()).collect();
    let trailing: String = raw
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let mut row = Row {
        raw: raw.to_owned(),
        eol: eol.to_owned(),
        leading,
        trailing,
        changed: false,
        kind: Kind::Raw,
        key: String::new(),
        value: String::new(),
    };
    if value.is_empty() {
        row.kind = Kind::Blank;
    } else if value.starts_with('#') {
        row.kind = Kind::Comment;
    } else if let Some((k, v)) = memory(value) {
        row.kind = Kind::Memory;
        row.key = k;
        row.value = v;
    } else if let Some((k, v)) = value
        .strip_prefix("-D")
        .and_then(|r| r.split_once('='))
        .filter(|(k, _)| no_space(k))
    {
        row.kind = Kind::Property;
        row.key = k.to_owned();
        row.value = v.to_owned();
    } else if let Some((sign, k)) = value
        .strip_prefix("-XX:")
        .and_then(|r| {
            r.chars()
                .next()
                .filter(|c| *c == '+' || *c == '-')
                .map(|c| (c, &r[1..]))
        })
        .filter(|(_, k)| no_space(k) && !k.contains('='))
    {
        row.kind = Kind::Toggle;
        row.key = k.to_owned();
        row.value = sign.to_string();
    } else if let Some((k, v)) = value
        .strip_prefix("-XX:")
        .and_then(|r| r.split_once('='))
        .filter(|(k, _)| no_space(k))
    {
        row.kind = Kind::Xx;
        row.key = k.to_owned();
        row.value = v.to_owned();
    } else {
        row.value = value.to_owned();
    }
    row
}

pub fn parse(text: &str) -> Model {
    let mut rows = Vec::new();
    let mut at = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            let eol_len = if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            // JS: /\r?\n/ — yalnız \n veya \r\n ayraçtır.
            if bytes[i] == b'\r' && eol_len == 1 {
                i += 1;
                continue;
            }
            rows.push(classify(&text[at..i], &text[i..i + eol_len]));
            i += eol_len;
            at = i;
        } else {
            i += 1;
        }
    }
    if at < text.len() {
        rows.push(classify(&text[at..], ""));
    }
    let eol = rows
        .iter()
        .find(|r| !r.eol.is_empty())
        .map_or("\n".to_owned(), |r| r.eol.clone());
    Model { rows, eol }
}

fn single_line(v: &str) -> bool {
    !v.contains(['\r', '\n', '\0'])
}

fn argument(row: &Row, index: usize) -> Result<String, String> {
    if !row.changed {
        return Ok(row.raw.clone());
    }
    let fail = |msg: &str| Err(format!("Satır {}: {msg}", index + 1));
    if !single_line(&row.value) {
        return fail("Bir satıra yalnız bir JVM seçeneği yazın.");
    }
    if matches!(row.kind, Kind::Property | Kind::Xx | Kind::Toggle)
        && !(no_space(&row.key) && !row.key.contains(['=', '\0']))
    {
        return fail("Geçerli bir seçenek adı yazın.");
    }
    let result = match row.kind {
        Kind::Memory => {
            let joined = format!("{}{}", row.key, row.value);
            match memory(&joined) {
                Some(_) => joined,
                None => return fail("Bellek miktarı ör. 512m, 2g."),
            }
        }
        Kind::Property => format!("-D{}={}", row.key, row.value),
        Kind::Xx => format!("-XX:{}={}", row.key, row.value),
        Kind::Toggle => format!("-XX:{}{}", row.value, row.key),
        _ => {
            if row.value.trim().is_empty() || row.value.trim().starts_with('#') {
                return fail("JVM seçeneği boş olamaz. Yorumlar Dosya görünümünde düzenlenir.");
            }
            row.value.clone()
        }
    };
    Ok(format!("{}{}{}", row.leading, result, row.trailing))
}

pub fn render(model: &Model) -> Result<String, String> {
    let mut out = String::new();
    for (i, row) in model.rows.iter().enumerate() {
        out.push_str(&argument(row, i)?);
        out.push_str(&row.eol);
    }
    Ok(out)
}

pub fn add(model: &mut Model, kind: Kind) {
    if let Some(last) = model.rows.last_mut() {
        if last.eol.is_empty() {
            last.eol = model.eol.clone();
        }
    }
    let mut row = Row {
        raw: String::new(),
        eol: model.eol.clone(),
        leading: String::new(),
        trailing: String::new(),
        changed: true,
        kind,
        key: String::new(),
        value: String::new(),
    };
    if kind == Kind::Memory {
        row.key = "-Xmx".into();
    }
    if kind == Kind::Toggle {
        row.value = "+".into();
    }
    model.rows.push(row);
}

/// Metin alanı CRLF'yi LF'ye çevirir: değişmediyse özgün baytlar, değiştiyse özgün satır sonu.
pub fn raw_edit(original: &str, input: &str) -> String {
    if normalize(original) == normalize(input) {
        return original.to_owned();
    }
    normalize(input).replace('\n', &parse(original).eol)
}

pub fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::Memory => "Bellek",
        Kind::Property => "Sistem özelliği (-D)",
        Kind::Xx => "JVM parametresi (-XX)",
        Kind::Toggle => "JVM bayrağı (+/−)",
        Kind::Raw => "Diğer seçenek",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_text_round_trips_byte_for_byte() {
        let text = "# not\r\n-Xmx512m\r\n  -Dspring.profiles.active=test  \r\n\r\n-XX:+UseG1GC\r\n-XX:MaxRAM=1g\r\n-javaagent:a.jar";
        assert_eq!(
            render(&parse(text)).unwrap(),
            format!("{text}\r\n").replace("a.jar\r\n", "a.jar")
        );
    }

    #[test]
    fn classifies_lines() {
        let m = parse("-Xmx2g\n-Dk=v w\n-XX:-Foo\n-XX:Bar=1\n-Xmx\nx y\n#c\n\n");
        let kinds: Vec<_> = m.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Memory,
                Kind::Property,
                Kind::Toggle,
                Kind::Xx,
                Kind::Raw,
                Kind::Raw,
                Kind::Comment,
                Kind::Blank
            ]
        );
        assert_eq!(m.rows[1].value, "v w");
        assert_eq!(m.rows[2].value, "-");
    }

    #[test]
    fn edits_keep_indent_and_validate() {
        let mut m = parse("  -Xmx512m  \n");
        m.rows[0].value = "2g".into();
        m.rows[0].changed = true;
        assert_eq!(render(&m).unwrap(), "  -Xmx2g  \n");
        m.rows[0].value = "lots".into();
        assert!(render(&m).unwrap_err().starts_with("Satır 1"));
        add(&mut m, Kind::Property);
        assert_eq!(m.rows.len(), 2);
    }

    #[test]
    fn raw_edit_preserves_original_when_only_endings_differ() {
        assert_eq!(raw_edit("a\r\nb\r\n", "a\nb\n"), "a\r\nb\r\n");
        assert_eq!(raw_edit("a\r\nb\r\n", "a\nc\n"), "a\r\nc\r\n");
    }
}
