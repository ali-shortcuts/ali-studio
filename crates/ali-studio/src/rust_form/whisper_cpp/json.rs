//! Minimal JSON parser, std-only.
//!
//! Parses exactly the JSON subset whisper-cli `-ojf` writes: objects,
//! arrays, strings (with escapes incl. `\uXXXX`), numbers, `true`,
//! `false`, `null`. No serde, no crates.io. Used only to read the
//! `-ojf` output file; it never evaluates anything.

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(*n as i64),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

pub fn parse(input: &str) -> Result<Json, String> {
    let mut p = Parser {
        chars: input.chars().collect(),
        pos: 0,
    };
    p.skip_ws();
    let v = p.value()?;
    p.skip_ws();
    if p.pos != p.chars.len() {
        return Err(format!("trailing data at byte {}", p.pos));
    }
    Ok(v)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        match self.next() {
            Some(got) if got == c => Ok(()),
            other => Err(format!("expected '{}', got {:?}", c, other)),
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('"') => Ok(Json::Str(self.string()?)),
            Some('t') => self.lit("true", Json::Bool(true)),
            Some('f') => self.lit("false", Json::Bool(false)),
            Some('n') => self.lit("null", Json::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            other => Err(format!("unexpected character {:?}", other)),
        }
    }

    fn lit(&mut self, word: &str, v: Json) -> Result<Json, String> {
        for expected in word.chars() {
            match self.next() {
                Some(got) if got == expected => {}
                other => return Err(format!("expected '{}', got {:?}", word, other)),
            }
        }
        Ok(v)
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-')
        {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|_| format!("bad number '{}'", text))
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.next() {
                None => return Err("unterminated string".to_string()),
                Some('"') => break,
                Some('\\') => match self.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let hex: String = (0..4).map(|_| self.next().unwrap_or('0')).collect();
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| format!("bad \\u escape '{}'", hex))?;
                        // Surrogate pairs (e.g. emoji): combine with a
                        // following \uXXXX low surrogate.
                        if (0xD800..0xDC00).contains(&code) {
                            if self.peek() == Some('\\') {
                                self.pos += 1; // backslash
                                if self.next() == Some('u') {
                                    let hex2: String =
                                        (0..4).map(|_| self.next().unwrap_or('0')).collect();
                                    if let Ok(lo) = u32::from_str_radix(&hex2, 16) {
                                        if (0xDC00..0xE000).contains(&lo) {
                                            let c =
                                                0x10000 + ((code - 0xD800) << 10) + (lo - 0xDC00);
                                            if let Some(ch) = char::from_u32(c) {
                                                out.push(ch);
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                            return Err("lone high surrogate".to_string());
                        }
                        match char::from_u32(code) {
                            Some(ch) => out.push(ch),
                            None => return Err(format!("bad unicode scalar {}", code)),
                        }
                    }
                    Some(other) => return Err(format!("bad escape '\\{}'", other)),
                    None => return Err("unterminated escape".to_string()),
                },
                Some(c) => out.push(c),
            }
        }
        Ok(out)
    }

    fn array(&mut self) -> Result<Json, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.next() {
                Some(',') => continue,
                Some(']') => break,
                other => return Err(format!("expected ',' or ']', got {:?}", other)),
            }
        }
        Ok(Json::Arr(items))
    }

    fn object(&mut self) -> Result<Json, String> {
        self.expect('{')?;
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            self.expect(':')?;
            let v = self.value()?;
            pairs.push((key, v));
            self.skip_ws();
            match self.next() {
                Some(',') => continue,
                Some('}') => break,
                other => return Err(format!("expected ',' or '}}', got {:?}", other)),
            }
        }
        Ok(Json::Obj(pairs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ojf_shape() {
        let doc = parse(
            r#"{"transcription":[{"timestamps":{"from":"00:00:00,000","to":"00:00:01,500"},"offsets":{"from":0,"to":1500},"text":" hello","tokens":[{"text":" hello","timestamps":{"from":"00:00:00,200","to":"00:00:01,400"},"offsets":{"from":200,"to":1400},"id":123,"p":0.9,"t_dtw_start":-1,"t_dtw":-1}]}]}"#,
        )
        .unwrap();
        let seg = &doc.get("transcription").unwrap().as_arr().unwrap()[0];
        assert_eq!(seg.get("text").unwrap().as_str(), Some(" hello"));
        assert_eq!(
            seg.get("offsets").unwrap().get("to").unwrap().as_i64(),
            Some(1500)
        );
        let tok = &seg.get("tokens").unwrap().as_arr().unwrap()[0];
        assert_eq!(tok.get("id").unwrap().as_i64(), Some(123));
    }

    #[test]
    fn rejects_trailing_data_and_bad_json() {
        assert!(parse("{} extra").is_err());
        assert!(parse("{").is_err());
        assert!(parse("\"unterminated").is_err());
    }

    #[test]
    fn unicode_escape_roundtrip() {
        let doc = parse(r#""a\u0041\ud83d\ude00""#).unwrap();
        assert_eq!(doc.as_str(), Some("aA\u{1F600}"));
    }
}
