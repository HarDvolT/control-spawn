//! A small JSON reader that loses less than serde_json does.
//!
//! serde_json gives up on the whole text for a number like `1e999`, half an emoji, or nesting that is too deep. Here only that
//! one value becomes [`Node::Broken`]. It also keeps names that appear twice, so they can be reported.

/// More than this in one file isn't a settings file. Today's biggest ones hold a colour for each light, well under 1 MB.
pub const MAX_BYTES: usize = 8 << 20;
const MAX_NODES: usize = 1_000_000;
/// The same depth as System.Text.Json.
const MAX_DEPTH: usize = 64;

// No Debug on purpose: a node can hold text that must not reach a log.
pub enum Node {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<Node>),
    Map(Vec<(String, Node)>),
    Broken,
}

#[derive(Clone, Copy)]
pub struct Number {
    /// Infinite when the file holds a number that is too big.
    pub value: f64,
    /// Only when it was written as a whole number: `5`, not `5.0`. C# makes the same difference.
    pub whole: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadText {
    NotJson,
    TooBig,
}

pub fn parse(text: &str) -> Result<Node, BadText> {
    if text.len() > MAX_BYTES {
        return Err(BadText::TooBig);
    }
    // Windows editors like to put this invisible mark in front.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = Parser { text, at: 0, nodes: 0 };
    let node = p.value(0)?;
    p.space();
    if p.at == text.len() { Ok(node) } else { Err(BadText::NotJson) }
}

/// The whole text as one number. C# also accepts numbers written between quotes.
pub fn number(text: &str) -> Option<Number> {
    let mut p = Parser { text, at: 0, nodes: 0 };
    let number = p.number().ok()?;
    (p.at == text.len()).then_some(number)
}

struct Parser<'t> {
    text: &'t str,
    at: usize,
    nodes: usize,
}

type Parsed<T> = Result<T, BadText>;

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn next(&mut self) -> Parsed<u8> {
        let byte = self.peek().ok_or(BadText::NotJson)?;
        self.at += 1;
        Ok(byte)
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str, node: Node) -> Parsed<Node> {
        if !self.text.as_bytes()[self.at..].starts_with(word.as_bytes()) {
            return Err(BadText::NotJson);
        }
        self.at += word.len();
        Ok(node)
    }

    fn value(&mut self, depth: usize) -> Parsed<Node> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(BadText::TooBig);
        }
        self.space();
        match self.peek().ok_or(BadText::NotJson)? {
            b'n' => self.word("null", Node::Null),
            b't' => self.word("true", Node::Bool(true)),
            b'f' => self.word("false", Node::Bool(false)),
            b'"' => Ok(self.string()?.map_or(Node::Broken, Node::Text)),
            b'[' | b'{' if depth == MAX_DEPTH => self.skip(),
            b'[' => self.list(depth),
            b'{' => self.map(depth),
            _ => self.number().map(Node::Number),
        }
    }

    fn list(&mut self, depth: usize) -> Parsed<Node> {
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.eat(b']') {
            return Ok(Node::List(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.space();
            match self.next()? {
                b',' => {}
                b']' => return Ok(Node::List(items)),
                _ => return Err(BadText::NotJson),
            }
        }
    }

    fn map(&mut self, depth: usize) -> Parsed<Node> {
        self.at += 1;
        let mut fields = Vec::new();
        self.space();
        if self.eat(b'}') {
            return Ok(Node::Map(fields));
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return Err(BadText::NotJson);
            }
            let name = self.string()?;
            self.space();
            if !self.eat(b':') {
                return Err(BadText::NotJson);
            }
            let value = self.value(depth + 1)?;
            // A name with half a character in it fits nothing we know. It counts as an unknown field.
            fields.push((name.unwrap_or_else(|| "\u{fffd}".into()), value));
            self.space();
            match self.next()? {
                b',' => {}
                b'}' => return Ok(Node::Map(fields)),
                _ => return Err(BadText::NotJson),
            }
        }
    }

    /// Jumps over nesting that is too deep, without going deeper itself.
    fn skip(&mut self) -> Parsed<Node> {
        let mut open = 0usize;
        loop {
            match self.peek().ok_or(BadText::NotJson)? {
                b'"' => {
                    self.string()?;
                    continue;
                }
                b'[' | b'{' => open += 1,
                b']' | b'}' => open -= 1,
                _ => {}
            }
            self.at += 1;
            if open == 0 {
                return Ok(Node::Broken);
            }
        }
    }

    /// `None` when it holds half of a character pair, such as `\ud800` on its own.
    fn string(&mut self) -> Parsed<Option<String>> {
        self.at += 1;
        let (mut out, mut whole) = (String::new(), true);
        loop {
            let start = self.at;
            while !matches!(self.peek(), None | Some(b'"' | b'\\' | 0..=0x1f)) {
                self.at += 1;
            }
            // Quotes, backslashes and control characters are single bytes, so this never cuts a character in half.
            out.push_str(&self.text[start..self.at]);
            match self.next()? {
                b'"' => return Ok(whole.then_some(out)),
                b'\\' => match self.escape()? {
                    Some(c) => out.push(c),
                    None => whole = false,
                },
                _ => return Err(BadText::NotJson),
            }
        }
    }

    fn escape(&mut self) -> Parsed<Option<char>> {
        Ok(Some(match self.next()? {
            c @ (b'"' | b'\\' | b'/') => char::from(c),
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex()?;
                if !(0xD800..0xDC00).contains(&first) {
                    return Ok(char::from_u32(first));
                }
                let back = self.at;
                if self.eat(b'\\') && self.eat(b'u') {
                    let second = self.hex()?;
                    if (0xDC00..0xE000).contains(&second) {
                        return Ok(char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)));
                    }
                }
                self.at = back;
                return Ok(None);
            }
            _ => return Err(BadText::NotJson),
        }))
    }

    fn hex(&mut self) -> Parsed<u32> {
        (0..4).try_fold(0, |all, _| {
            let digit = char::from(self.next()?).to_digit(16).ok_or(BadText::NotJson)?;
            Ok(all * 16 + digit)
        })
    }

    fn digits(&mut self) -> Parsed<()> {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        if self.at > start { Ok(()) } else { Err(BadText::NotJson) }
    }

    fn number(&mut self) -> Parsed<Number> {
        let start = self.at;
        self.eat(b'-');
        if !self.eat(b'0') {
            self.digits()?;
        }
        let mut whole = true;
        if self.eat(b'.') {
            whole = false;
            self.digits()?;
        }
        if self.eat(b'e') || self.eat(b'E') {
            whole = false;
            let _ = self.eat(b'+') || self.eat(b'-');
            self.digits()?;
        }
        let text = &self.text[start..self.at];
        let value = text.parse().map_err(|_| BadText::NotJson)?;
        Ok(Number { value, whole: whole.then(|| text.parse().ok()).flatten() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::Value;

    fn same(node: &Node, value: &Value) -> bool {
        match (node, value) {
            (Node::Null, Value::Null) => true,
            (Node::Bool(a), Value::Bool(b)) => a == b,
            (Node::Number(a), Value::Number(b)) => b.as_f64() == Some(a.value) && b.as_i64() == a.whole,
            (Node::Text(a), Value::String(b)) => a == b,
            (Node::List(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
            (Node::Map(a), Value::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(name, a)| b.get(name).is_some_and(|b| same(a, b)))
            }
            _ => false,
        }
    }
    fn json() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            (-1e6..1e6f64).prop_map(Value::from),
            any::<String>().prop_map(Value::from),
        ];
        leaf.prop_recursive(5, 60, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
                prop::collection::btree_map(any::<String>(), inner, 0..6)
                    .prop_map(|m| Value::Object(m.into_iter().collect::<serde_json::Map<_, _>>())),
            ]
        })
    }

    proptest! {
        #[test]
        fn reads_what_serde_json_reads(value in json(), pretty: bool) {
            let text = if pretty { serde_json::to_string_pretty(&value) } else { serde_json::to_string(&value) }.unwrap();
            prop_assert!(same(&parse(&text).ok().unwrap(), &value), "{}", text);
        }

        #[test]
        fn refuses_what_serde_json_refuses(text in r#"[\[\]{}",:0-9.eE+\-ntrufals \\]{0,24}"#) {
            // The other way round doesn't hold: we read a few things it gives up on.
            if serde_json::from_str::<Value>(&text).is_ok() {
                prop_assert!(parse(&text).is_ok(), "{}", text);
            } else if parse(&text).is_ok() {
                prop_assert!(text.contains(['e', 'E', '\\']), "{}", text);
            }
        }
    }

    #[test]
    fn refuses_broken_text() {
        for text in [
            "",
            " ",
            "{",
            "[1,]",
            r#"{"a":1,}"#,
            "{a:1}",
            "01",
            "1.",
            ".5",
            "+1",
            "1e",
            "NaN",
            "nul",
            "[1] 2",
            "// no\n1",
            "\"a\nb\"",
            r#""\x""#,
            r#""\u12g4""#,
            r#""open"#,
            "\0\0\0\0",
        ] {
            assert!(matches!(parse(text), Err(BadText::NotJson)), "{text:?}");
        }
    }

    #[test]
    fn one_impossible_value_does_not_cost_the_rest() {
        let deep = "[".repeat(200_000) + &"]".repeat(200_000);
        for bad in [r#""\ud800""#, r#""\ud800\u0041""#, deep.as_str()] {
            let Ok(Node::List(items)) = parse(&format!("[{bad},7]")) else { panic!() };
            assert_eq!(items.len(), 2);
            assert!(matches!(items[1], Node::Number(Number { whole: Some(7), .. })));
        }
        assert!(matches!(parse("1e999"), Ok(Node::Number(n)) if n.value.is_infinite()));
        assert!(matches!(parse(r#""\ud83c\udf5f""#), Ok(Node::Text(t)) if t == "🍟"));
        assert!(matches!(parse("\u{feff}{}"), Ok(Node::Map(_))));
    }

    #[test]
    fn a_huge_file_is_refused() {
        assert!(matches!(parse(&" ".repeat(MAX_BYTES + 1)), Err(BadText::TooBig)));
        assert!(matches!(parse(&format!("[{}0]", "0,".repeat(MAX_NODES))), Err(BadText::TooBig)));
    }
}
