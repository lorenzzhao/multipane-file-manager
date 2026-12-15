//! A small regular-expression matcher for the search feature.
//!
//! Supported: literals, `.`, classes `[a-z0-9_]` / `[^...]` (with `\d \w \s` inside), `\d \D \w \W \s \S`,
//! `\b \B`, `^` and `$` (they match at every line start / end), groups `( )` and `(?: )`, alternation `|`,
//! the quantifiers `* + ? {n} {n,} {n,m}` (a trailing `?` is accepted and ignored: only "does it match"
//! is asked), and the escapes `\n \t \r` and escaped punctuation. Not supported: back-references,
//! look-around, named groups, possessive quantifiers.
//!
//! Matching simulates all alternatives side by side, so the run time is linear in the text and a hostile
//! pattern cannot make a search hang (no catastrophic backtracking).

use std::fmt;

const MAX_PROGRAM: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub struct RegexError(pub String);

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

fn err<T>(msg: &str) -> Result<T, RegexError> {
    Err(RegexError(msg.to_owned()))
}

#[derive(Debug, Clone)]
enum Item {
    Range(char, char),
    Digit(bool), // true = negated
    Word(bool),
    Space(bool),
}

#[derive(Debug, Clone)]
struct Set {
    items: Vec<Item>,
    negated: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Set {
    fn has(&self, c: char) -> bool {
        let hit = self.items.iter().any(|i| match *i {
            Item::Range(a, b) => a <= c && c <= b,
            Item::Digit(neg) => c.is_ascii_digit() != neg,
            Item::Word(neg) => is_word(c) != neg,
            Item::Space(neg) => c.is_whitespace() != neg,
        });
        hit != self.negated
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Assert {
    LineStart,
    LineEnd,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Debug, Clone)]
enum Node {
    Empty,
    Char(char),
    Any,
    Set(Set),
    Assert(Assert),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    _src: &'a str,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn alt(&mut self) -> Result<Node, RegexError> {
        let mut branches = vec![self.cat()?];
        while self.eat('|') {
            branches.push(self.cat()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Node::Alt(branches) })
    }

    fn cat(&mut self) -> Result<Node, RegexError> {
        let mut parts = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            parts.push(self.repeat()?);
        }
        Ok(match parts.len() {
            0 => Node::Empty,
            1 => parts.pop().unwrap(),
            _ => Node::Cat(parts),
        })
    }

    fn repeat(&mut self) -> Result<Node, RegexError> {
        let mut node = self.atom()?;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => { self.pos += 1; (0, None) }
                Some('+') => { self.pos += 1; (1, None) }
                Some('?') => { self.pos += 1; (0, Some(1)) }
                Some('{') => match self.braces() {
                    Some(b) => b,
                    None => break, // not a quantifier: the `{` is a literal, read by the next atom
                },
                _ => break,
            };
            self.eat('?'); // lazy marker: irrelevant for "does it match"
            if matches!(node, Node::Assert(_)) {
                return err("nothing to repeat");
            }
            node = Node::Repeat(Box::new(node), min, max);
        }
        Ok(node)
    }

    /// Reads `{n}`, `{n,}` or `{n,m}` at the cursor and moves past it; `None` (cursor unchanged) otherwise.
    fn braces(&mut self) -> Option<(u32, Option<u32>)> {
        let start = self.pos;
        let mut i = start + 1;
        let num = |i: &mut usize, chars: &[char]| -> Option<u32> {
            let from = *i;
            while chars.get(*i).is_some_and(char::is_ascii_digit) {
                *i += 1;
            }
            chars[from..*i].iter().collect::<String>().parse().ok()
        };
        let min = num(&mut i, &self.chars)?;
        let max = if self.chars.get(i) == Some(&',') {
            i += 1;
            if self.chars.get(i) == Some(&'}') { None } else { Some(num(&mut i, &self.chars)?) }
        } else {
            Some(min)
        };
        if self.chars.get(i) != Some(&'}') {
            return None;
        }
        self.pos = i + 1;
        Some((min, max))
    }

    fn atom(&mut self) -> Result<Node, RegexError> {
        let Some(c) = self.peek() else { return err("unexpected end of pattern") };
        self.pos += 1;
        Ok(match c {
            '(' => {
                if self.peek() == Some('?') {
                    self.pos += 1;
                    if !self.eat(':') {
                        return err("only (?: ) groups are supported");
                    }
                }
                let inner = self.alt()?;
                if !self.eat(')') {
                    return err("missing )");
                }
                inner
            }
            '[' => self.class()?,
            '.' => Node::Any,
            '^' => Node::Assert(Assert::LineStart),
            '$' => Node::Assert(Assert::LineEnd),
            '*' | '+' | '?' => return err("nothing to repeat"),
            '\\' => self.escape()?,
            c => Node::Char(c),
        })
    }

    fn escape(&mut self) -> Result<Node, RegexError> {
        let Some(c) = self.peek() else { return err("pattern ends with \\") };
        self.pos += 1;
        let set = |i: Item| Node::Set(Set { items: vec![i], negated: false });
        Ok(match c {
            'd' => set(Item::Digit(false)),
            'D' => set(Item::Digit(true)),
            'w' => set(Item::Word(false)),
            'W' => set(Item::Word(true)),
            's' => set(Item::Space(false)),
            'S' => set(Item::Space(true)),
            'b' => Node::Assert(Assert::WordBoundary),
            'B' => Node::Assert(Assert::NotWordBoundary),
            'n' => Node::Char('\n'),
            't' => Node::Char('\t'),
            'r' => Node::Char('\r'),
            c if c.is_ascii_alphanumeric() => return err(&format!("unknown escape \\{c}")),
            c => Node::Char(c),
        })
    }

    fn class(&mut self) -> Result<Node, RegexError> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else { return err("missing ]") };
            self.pos += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            let lo = if c == '\\' {
                let Some(e) = self.peek() else { return err("missing ]") };
                self.pos += 1;
                match e {
                    'd' => { items.push(Item::Digit(false)); continue; }
                    'D' => { items.push(Item::Digit(true)); continue; }
                    'w' => { items.push(Item::Word(false)); continue; }
                    'W' => { items.push(Item::Word(true)); continue; }
                    's' => { items.push(Item::Space(false)); continue; }
                    'S' => { items.push(Item::Space(true)); continue; }
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    e if e.is_ascii_alphanumeric() => return err(&format!("unknown escape \\{e}")),
                    e => e,
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.pos += 1;
                let mut hi = self.chars[self.pos];
                self.pos += 1;
                if hi == '\\' {
                    let Some(e) = self.peek() else { return err("missing ]") };
                    self.pos += 1;
                    hi = e;
                }
                if hi < lo {
                    return err("reversed range in [ ]");
                }
                items.push(Item::Range(lo, hi));
            } else {
                items.push(Item::Range(lo, lo));
            }
        }
        Ok(Node::Set(Set { items, negated }))
    }
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char),
    Any,
    Set(Set),
    Assert(Assert),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

fn emit(node: &Node, prog: &mut Vec<Inst>) -> Result<(), RegexError> {
    if prog.len() > MAX_PROGRAM {
        return err("pattern too large");
    }
    match node {
        Node::Empty => {}
        Node::Char(c) => prog.push(Inst::Char(*c)),
        Node::Any => prog.push(Inst::Any),
        Node::Set(s) => prog.push(Inst::Set(s.clone())),
        Node::Assert(a) => prog.push(Inst::Assert(*a)),
        Node::Cat(parts) => {
            for p in parts {
                emit(p, prog)?;
            }
        }
        Node::Alt(branches) => {
            let mut jumps = Vec::new();
            for (i, b) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split = prog.len();
                    prog.push(Inst::Split(split + 1, 0));
                    emit(b, prog)?;
                    jumps.push(prog.len());
                    prog.push(Inst::Jmp(0));
                    let next = prog.len();
                    prog[split] = Inst::Split(split + 1, next);
                } else {
                    emit(b, prog)?;
                }
            }
            let end = prog.len();
            for j in jumps {
                prog[j] = Inst::Jmp(end);
            }
        }
        Node::Repeat(inner, min, max) => {
            for _ in 0..*min {
                emit(inner, prog)?;
            }
            match max {
                None => {
                    // L1: split L2, L3; L2: inner; jmp L1; L3:
                    let split = prog.len();
                    prog.push(Inst::Split(split + 1, 0));
                    emit(inner, prog)?;
                    prog.push(Inst::Jmp(split));
                    let end = prog.len();
                    prog[split] = Inst::Split(split + 1, end);
                }
                Some(max) => {
                    let mut splits = Vec::new();
                    for _ in *min..*max {
                        splits.push(prog.len());
                        prog.push(Inst::Split(0, 0));
                        emit(inner, prog)?;
                    }
                    let end = prog.len();
                    for s in splits {
                        prog[s] = Inst::Split(s + 1, end);
                    }
                }
            }
        }
    }
    if prog.len() > MAX_PROGRAM {
        return err("pattern too large");
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Regex {
    prog: Vec<Inst>,
    ignore_case: bool,
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Regex {
    pub fn new(pattern: &str, ignore_case: bool) -> Result<Regex, RegexError> {
        let mut p = Parser { chars: pattern.chars().collect(), pos: 0, _src: pattern };
        let node = p.alt()?;
        if p.pos < p.chars.len() {
            return err("unmatched )");
        }
        let mut prog = Vec::new();
        emit(&node, &mut prog)?;
        prog.push(Inst::Match);
        Ok(Regex { prog, ignore_case })
    }

    fn consumes(&self, inst: &Inst, c: char) -> bool {
        match inst {
            Inst::Char(x) => *x == c || (self.ignore_case && fold(*x) == fold(c)),
            Inst::Any => c != '\n',
            Inst::Set(s) => {
                s.has(c) || (self.ignore_case && (s.has(fold(c)) || c.to_uppercase().any(|u| s.has(u))))
            }
            _ => false,
        }
    }

    /// Follows the empty transitions from `pc` at a position between `prev` and `next` and adds the
    /// instructions that consume a character (or match) to `list`.
    fn close(&self, pc: usize, prev: Option<char>, next: Option<char>, mark: &mut [u32], gen: u32, list: &mut Vec<usize>) {
        let mut stack = vec![pc];
        while let Some(pc) = stack.pop() {
            if mark[pc] == gen {
                continue;
            }
            mark[pc] = gen;
            match &self.prog[pc] {
                Inst::Jmp(t) => stack.push(*t),
                Inst::Split(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Inst::Assert(a) => {
                    let ok = match a {
                        Assert::LineStart => prev.map_or(true, |c| c == '\n'),
                        Assert::LineEnd => next.map_or(true, |c| c == '\n'),
                        Assert::WordBoundary => prev.is_some_and(is_word) != next.is_some_and(is_word),
                        Assert::NotWordBoundary => prev.is_some_and(is_word) == next.is_some_and(is_word),
                    };
                    if ok {
                        stack.push(pc + 1);
                    }
                }
                _ => list.push(pc),
            }
        }
    }

    /// True when the pattern matches anywhere in `text`.
    pub fn is_match(&self, text: &str) -> bool {
        let mut mark = vec![0u32; self.prog.len()];
        let mut gen = 1u32;
        let mut it = text.chars();
        let mut next = it.next();
        let mut cur = Vec::new();
        let mut nxt = Vec::new();
        self.close(0, None, next, &mut mark, gen, &mut cur);
        loop {
            if cur.iter().any(|&pc| matches!(self.prog[pc], Inst::Match)) {
                return true;
            }
            let Some(c) = next else { return false };
            let after = it.next();
            gen += 1;
            nxt.clear();
            for &pc in &cur {
                if self.consumes(&self.prog[pc], c) {
                    self.close(pc + 1, Some(c), after, &mut mark, gen, &mut nxt);
                }
            }
            self.close(0, Some(c), after, &mut mark, gen, &mut nxt); // a match may also start here
            std::mem::swap(&mut cur, &mut nxt);
            next = after;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, t: &str) -> bool {
        Regex::new(p, false).unwrap().is_match(t)
    }

    #[test]
    fn literals_and_classes() {
        assert!(m("abc", "xxabcxx"));
        assert!(!m("abc", "ab"));
        assert!(m("a.c", "abc"));
        assert!(!m("a.c", "a\nc"));
        assert!(m("[a-c]+x", "zzbcax"));
        assert!(m("[^0-9]", "1a"));
        assert!(!m("[^0-9]", "123"));
        assert!(m(r"\d{3}-\d{2,}", "tel 555-1234"));
        assert!(!m(r"\d{3}-\d{2,}", "55-1234"));
        assert!(m(r"[\d_]+", "a_b"));
        assert!(m(r"a{,2}", "a{,2}"), "an unfinished {{ is a literal");
    }

    #[test]
    fn alternation_groups_and_repeats() {
        assert!(m("^(foo|bar)baz$", "barbaz"));
        assert!(!m("^(foo|bar)baz$", "bazbaz"));
        assert!(m("(?:ab)+c", "ababc"));
        assert!(!m("^(?:ab)+c", "aabc"));
        assert!(m("colou?r", "color"));
        assert!(m("x*", ""));
        assert!(m("a{2}", "caab"));
        assert!(!m("a{2}", "cab"));
    }

    #[test]
    fn anchors_and_word_boundaries() {
        assert!(m("^b", "a\nb"));
        assert!(m("a$", "a\nb"));
        assert!(m(r"\bcat\b", "a cat sat"));
        assert!(!m(r"\bcat\b", "concatenate"));
        assert!(m(r"\Bcat\B", "concatenate"));
    }

    #[test]
    fn case_folding_and_unicode() {
        assert!(Regex::new("HELLO", true).unwrap().is_match("say hello"));
        assert!(!Regex::new("HELLO", false).unwrap().is_match("say hello"));
        assert!(Regex::new("[a-z]+", true).unwrap().is_match("ABC"));
        assert!(m("ä+ö", "määäö"));
    }

    #[test]
    fn errors_are_reported() {
        for bad in ["(", ")", "[a", "*a", "a**", "\\", "a{2", r"\q", "[z-a]", "(?=a)"] {
            let r = Regex::new(bad, false);
            // `a{2` is a literal, and `a**` stacks quantifiers, which this matcher allows.
            if !matches!(bad, "a{2" | "a**") {
                assert!(r.is_err(), "{bad} should be rejected");
            }
        }
    }

    #[test]
    fn hostile_patterns_run_in_linear_time() {
        let text = "a".repeat(5000) + "b";
        assert!(!m("^(a+)+$", &text));
        assert!(!m("(a|aa)+$c", &text));
        assert!(Regex::new("(((a{100}){100}){100})", false).is_err(), "huge programs are refused");
    }
}
