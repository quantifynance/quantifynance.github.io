//! Just enough CSV for broker exports: quoted fields (with `""` escapes and
//! line breaks inside), comma or semicolon separated, UTF-8 with or without
//! BOM. All values stay text.

pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn parse(text: &str) -> Result<Table, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut records = records(text, sniff(text))?.into_iter();
        let header = records.next().ok_or("empty CSV")?;
        let mut rows = Vec::new();
        for (i, mut row) in records.enumerate() {
            if row.len() > header.len() {
                return Err(format!(
                    "data row {}: {} fields, header has {}",
                    i + 1,
                    row.len(),
                    header.len()
                ));
            }
            row.resize(header.len(), String::new());
            rows.push(row);
        }
        Ok(Table { header, rows })
    }

    pub fn column(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|h| h == name)
    }

    /// Names in `required` that the header lacks, sorted.
    pub fn missing(&self, required: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = required
            .iter()
            .filter(|c| self.column(c).is_none())
            .map(|c| c.to_string())
            .collect();
        out.sort();
        out
    }
}

/// The delimiter, comma or semicolon: whichever occurs more often outside
/// quotes in the header line (a tie, e.g. a one-column file, is a comma).
fn sniff(text: &str) -> char {
    let (mut quoted, mut commas, mut semicolons) = (false, 0, 0);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' if !quoted => break,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semicolons += 1,
            _ => {}
        }
    }
    if semicolons > commas {
        ';'
    } else {
        ','
    }
}

fn records(text: &str, delim: char) -> Result<Vec<Vec<String>>, String> {
    #[derive(PartialEq)]
    enum State {
        Start,
        Unquoted,
        Quoted,
        QuoteInQuoted,
    }
    let mut out = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut state = State::Start;
    let mut chars = text.chars().peekable();
    let end_row = |row: &mut Vec<String>, field: &mut String, out: &mut Vec<Vec<String>>| {
        row.push(std::mem::take(field));
        let row = std::mem::take(row);
        if !(row.len() == 1 && row[0].is_empty()) {
            out.push(row);
        }
    };
    while let Some(c) = chars.next() {
        let newline = c == '\n' || c == '\r';
        if c == '\r' && state != State::Quoted && chars.peek() == Some(&'\n') {
            chars.next();
        }
        state = match state {
            State::Quoted if c == '"' => State::QuoteInQuoted,
            State::Quoted => {
                field.push(c);
                State::Quoted
            }
            State::Start if c == '"' => State::Quoted,
            State::QuoteInQuoted if c == '"' => {
                field.push('"');
                State::Quoted
            }
            _ if c == delim => {
                row.push(std::mem::take(&mut field));
                State::Start
            }
            _ if newline => {
                end_row(&mut row, &mut field, &mut out);
                State::Start
            }
            _ => {
                field.push(c);
                State::Unquoted
            }
        };
    }
    match state {
        State::Quoted => return Err("CSV ends inside a quoted field".into()),
        State::Start if row.is_empty() => {}
        _ => end_row(&mut row, &mut field, &mut out),
    }
    Ok(out)
}

/// CSV text with a comma, quoting only fields that need it , `\n` line
/// ends.
pub fn write(header: &[&str], rows: &[Vec<&str>]) -> String {
    let line = |fields: &[&str]| -> String {
        let quoted: Vec<String> = fields
            .iter()
            .map(|f| {
                if f.contains([',', '"', '\n', '\r']) {
                    format!("\"{}\"", f.replace('"', "\"\""))
                } else {
                    f.to_string()
                }
            })
            .collect();
        quoted.join(",") + "\n"
    };
    let mut out = line(header);
    for r in rows {
        out += &line(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_escapes_line_breaks_and_bom() {
        let t = Table::parse("\u{feff}\"a\";b;c\r\n\"x;\"\"y\"\"\nz\";2\r\n\r\n3;;4\n").unwrap();
        assert_eq!(t.header, ["a", "b", "c"]);
        assert_eq!(t.rows, [vec!["x;\"y\"\nz", "2", ""], vec!["3", "", "4"]]);
    }

    #[test]
    fn comma_wins_a_tie_and_too_many_fields_fail() {
        let t = Table::parse("a\n1").unwrap();
        assert_eq!(t.rows, [vec!["1"]]);
        assert!(Table::parse("a,b\n1,2,3").is_err());
        assert!(Table::parse("a,b\n\"1,2").is_err());
    }

    #[test]
    fn write_round_trips() {
        let text = write(&["a", "b"], &[vec!["x,\"y\"", ""]]);
        assert_eq!(text, "a,b\n\"x,\"\"y\"\"\",\n");
        let t = Table::parse(&text).unwrap();
        assert_eq!(t.rows, [vec!["x,\"y\"", ""]]);
    }
}
