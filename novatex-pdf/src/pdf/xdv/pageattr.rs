// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.6: the entries a XeTeX page's `pageattr` adds to its page
//! object. Checked and split here, so that nothing in them can leave the
//! page's dictionary.

/// The longest text and the deepest array or dictionary in it.
const MAX_LENGTH: usize = 1 << 20;
const MAX_DEPTH: usize = 64;

/// The keys the writer gives itself.
const OWN: [&[u8]; 5] = [b"Type", b"Parent", b"Contents", b"Resources", b"Annots"];

/// A page's own entries as they are written, each once.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageAttr {
    pub(crate) text: Vec<u8>,
    /// It has a /MediaBox: the writer's is left out.
    pub(crate) media_box: bool,
}

impl PageAttr {
    /// `/Key value` pairs; the last value of a key counts. `n 0 R` is the
    /// job's object n, null beyond its `objects`.
    pub(crate) fn parse(source: &[u8], objects: usize) -> Result<Self, &'static str> {
        if source.len() > MAX_LENGTH {
            return Err("longer than 2^20 bytes");
        }
        let mut lexer = Lexer { source, at: 0, objects };
        let mut order: Vec<Vec<u8>> = Vec::new();
        let mut values: std::collections::HashMap<Vec<u8>, Vec<u8>> = std::collections::HashMap::new();
        loop {
            lexer.white();
            if lexer.at == source.len() {
                break;
            }
            let key = lexer.name()?;
            let mut value = Vec::new();
            lexer.value(&mut value, 0)?;
            if OWN.contains(&key.as_slice()) {
                continue;
            }
            if values.insert(key.clone(), value).is_none() {
                order.push(key);
            }
        }
        let mut text = Vec::new();
        for key in &order {
            text.push(b' ');
            write_name(key, &mut text);
            text.push(b' ');
            text.extend_from_slice(&values[key]);
        }
        Ok(Self { text, media_box: values.contains_key(&b"MediaBox"[..]) })
    }
}

fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn is_regular(byte: u8) -> bool {
    !is_white(byte) && !b"()<>[]{}/%".contains(&byte)
}

fn write_name(name: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for &byte in name {
        if byte.is_ascii_graphic() && is_regular(byte) && byte != b'#' {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("#{byte:02X}").as_bytes());
        }
    }
}

struct Lexer<'s> {
    source: &'s [u8],
    at: usize,
    objects: usize,
}

impl<'s> Lexer<'s> {
    fn peek(&self) -> Option<u8> {
        self.source.get(self.at).copied()
    }

    /// White space and comments.
    fn white(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b'%' {
                while self.peek().is_some_and(|byte| byte != b'\n' && byte != b'\r') {
                    self.at += 1;
                }
            } else if is_white(byte) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// Regular characters, perhaps none.
    fn word(&mut self) -> &'s [u8] {
        let start = self.at;
        while self.peek().is_some_and(is_regular) {
            self.at += 1;
        }
        &self.source[start..self.at]
    }

    /// A name, its #xx read.
    fn name(&mut self) -> Result<Vec<u8>, &'static str> {
        if self.peek() != Some(b'/') {
            return Err("a key is not a name");
        }
        self.at += 1;
        let word = self.word();
        let mut name = Vec::with_capacity(word.len());
        let mut rest = word;
        while let Some((&byte, after)) = rest.split_first() {
            let digit = |at: usize| after.get(at).and_then(|&byte| (byte as char).to_digit(16));
            match (byte, digit(0), digit(1)) {
                (b'#', Some(high), Some(low)) => {
                    name.push((high * 16 + low) as u8);
                    rest = &after[2..];
                }
                (b'#', ..) => return Err("a # in a name without two digits"),
                _ => {
                    name.push(byte);
                    rest = after;
                }
            }
        }
        Ok(name)
    }

    /// One object, copied to `out`.
    fn value(&mut self, out: &mut Vec<u8>, depth: usize) -> Result<(), &'static str> {
        if depth > MAX_DEPTH {
            return Err("nested more than 64 deep");
        }
        self.white();
        let start = self.at;
        match self.peek().ok_or("a key without a value")? {
            b'/' => {
                let name = self.name()?;
                write_name(&name, out);
            }
            b'(' => {
                let mut open = 0usize;
                loop {
                    match self.peek().ok_or("a string without an end")? {
                        b'\\' => self.at += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    self.at += 1;
                    if open == 0 {
                        break;
                    }
                }
                out.extend_from_slice(self.source.get(start..self.at).ok_or("a string without an end")?);
            }
            b'<' if self.source.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                out.extend_from_slice(b"<<");
                loop {
                    self.white();
                    if self.source[self.at..].starts_with(b">>") {
                        self.at += 2;
                        break;
                    }
                    let key = self.name()?;
                    out.push(b' ');
                    write_name(&key, out);
                    out.push(b' ');
                    self.value(out, depth + 1)?;
                }
                out.extend_from_slice(b" >>");
            }
            b'<' => {
                self.at += 1;
                while let Some(byte) = self.peek().filter(|&byte| byte != b'>') {
                    if !byte.is_ascii_hexdigit() && !is_white(byte) {
                        return Err("a hexadecimal string with another character");
                    }
                    self.at += 1;
                }
                self.at += 1;
                out.extend_from_slice(self.source.get(start..self.at).ok_or("a string without an end")?);
            }
            b'[' => {
                self.at += 1;
                out.push(b'[');
                loop {
                    self.white();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        break;
                    }
                    if out.last() != Some(&b'[') {
                        out.push(b' ');
                    }
                    self.value(out, depth + 1)?;
                }
                out.push(b']');
            }
            byte if is_regular(byte) => {
                let word = self.word();
                if let Some(number) = self.reference(word) {
                    if (1..=self.objects).contains(&number) {
                        out.extend_from_slice(format!("{number} 0 R").as_bytes());
                    } else {
                        out.extend_from_slice(b"null");
                    }
                } else if is_number(word) || matches!(word, b"true" | b"false" | b"null") {
                    out.extend_from_slice(word);
                } else {
                    return Err("a word that is no value");
                }
            }
            _ => return Err("a delimiter where a value starts"),
        }
        Ok(())
    }

    /// The object number, when `word` starts `n g R`. The job's objects all
    /// have generation 0: 0 stands for another.
    fn reference(&mut self, word: &[u8]) -> Option<usize> {
        let digits = |word: &[u8]| !word.is_empty() && word.iter().all(u8::is_ascii_digit);
        if !digits(word) {
            return None;
        }
        let save = self.at;
        self.white();
        let generation = self.word();
        self.white();
        if digits(generation) && self.word() == b"R" {
            let number = std::str::from_utf8(word).ok()?.parse().unwrap_or(0);
            return Some(if generation.iter().all(|&digit| digit == b'0') { number } else { 0 });
        }
        self.at = save;
        None
    }
}

fn is_number(word: &[u8]) -> bool {
    let digits = word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"+")).unwrap_or(word);
    digits.iter().any(u8::is_ascii_digit)
        && digits.iter().all(|byte| byte.is_ascii_digit() || *byte == b'.')
        && digits.iter().filter(|&&byte| byte == b'.').count() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<String, &'static str> {
        PageAttr::parse(source.as_bytes(), 9).map(|attr| String::from_utf8(attr.text).unwrap())
    }

    #[test]
    fn entries_are_split_and_written_once() {
        let good = |source: &str, want: &str| assert_eq!(parse(source).as_deref(), Ok(want), "{source}");
        good("", "");
        good(" % nothing\n", "");
        good("/Rotate 90", " /Rotate 90");
        good("/Rotate 90/Rotate -90 % last", " /Rotate -90");
        good("/Rotate 90 /Tabs /S /Rot#61te 0", " /Rotate 0 /Tabs /S");
        good("/Type/X/Parent 1 0 R/Contents[2 0 R]/Resources<</A(>>)>>/Annots[]/#54ype 1", "");
        good("/Group<</S/Transparency/CS/DeviceRGB/I true%x>>\n/K false>>", " /Group << /S /Transparency /CS /DeviceRGB /I true /K false >>");
        good("/A[1 2 0 R 3 .5 -1. (a\\)(b)) <4 1>null]", " /A [1 2 0 R 3 .5 -1. (a\\)(b)) <4 1> null]");
        good("/A 10 0 R/B 0 0 R/C 9 0 R/D 1 1 R/E 99999999999999999999999 0 R", " /A null /B null /C 9 0 R /D null /E null");
        assert!(PageAttr::parse(b"/Media#42ox [0 0 1 1]", 0).unwrap().media_box);
        assert!(!PageAttr::parse(b"/A << /MediaBox 1 >>", 0).unwrap().media_box);
        let nested = |depth: usize| format!("/A {}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse(&nested(64)).is_ok());
        assert_eq!(parse(&nested(66)), Err("nested more than 64 deep"));
        assert!(parse(&nested(500_000)).is_err());
        assert!(parse(&format!("/A ({})", "x".repeat(MAX_LENGTH))).is_err());
    }

    #[test]
    fn anything_else_is_an_error() {
        for source in [
            "90", "/Rotate", "/Rotate 90 90", ">>", "/A >>", "/A <<", "/A << /B >>", "/A << 1 2 >>", "/A [", "/A ]", "/A (", "/A (\\", "/A (()", "/A (\\)", "/A <", "/A <4", "/A <4z>",
            "/A <</B 1>", "/A 1 0 obj", "/A endobj", "/A stream", "/A 1-2", "/A 1.2.3", "/A .", "/A -", "/A {", "/A )", "/A#4 1", "/A % 1", "/A <<>> stream", "/A 1 >> endobj 7 0 obj <<",
        ] {
            assert!(parse(source).is_err(), "{source}: {:?}", parse(source));
        }
    }
}
