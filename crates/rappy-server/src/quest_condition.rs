//! Quest unlock conditions (`available_if` / `enabled_if` in `quests.toml`), in newserv's expression syntax
//! (`ExpressionEnvironment.hh` @e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`), limited to what a GC game knows:
//! `V_NumPlayers`, `V_V1Present` (always 0: no Dreamcast v1 players yet), `V_Event` (the game's holiday event),
//! `P_SID` (the player's section id), `CC_Ep1_1`-`CC_Ep1_9` / `CC_Ep2_1`-`CC_Ep2_5` (that online challenge stage
//! cleared). Operators: `!`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`, parentheses; numbers are decimal or 0x hex.
//! Quest flags (`F_...`) and team rewards (`T_...`) are Blue Burst data a GC client does not report: refused at load.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition(Expr);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Num(i64),
    Var(Var),
    Not(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Var {
    NumPlayers,
    V1Present,
    Event,
    SectionId,
    Ep1Cleared(u8),
    Ep2Cleared(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// What a condition is evaluated against: the game, and one player in it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Env {
    pub num_players: usize,
    /// The game's holiday event (`gc_lobby::EVENT_NAMES`).
    pub event: u8,
    pub section_id: u8,
    /// Bit n set: online challenge stage n+1 cleared.
    pub ep1_cleared: u16,
    pub ep2_cleared: u8,
}

const MAX_LEN: usize = 256;

impl Condition {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_LEN {
            return Err(format!("longer than {MAX_LEN} characters"));
        }
        let tokens = tokenize(text)?;
        let mut p = Parser { tokens, at: 0 };
        let e = p.or()?;
        match p.tokens.get(p.at) {
            None => Ok(Self(e)),
            Some(t) => Err(format!("unexpected {t:?}")),
        }
    }

    pub fn holds(&self, env: &Env) -> bool {
        eval(&self.0, env) != 0
    }
}

fn eval(e: &Expr, env: &Env) -> i64 {
    match e {
        Expr::Num(n) => *n,
        Expr::Var(v) => match *v {
            Var::NumPlayers => env.num_players as i64,
            Var::V1Present => 0,
            Var::Event => i64::from(env.event),
            Var::SectionId => i64::from(env.section_id),
            Var::Ep1Cleared(n) => i64::from(env.ep1_cleared >> (n - 1) & 1),
            Var::Ep2Cleared(n) => i64::from(env.ep2_cleared >> (n - 1) & 1),
        },
        Expr::Not(e) => i64::from(eval(e, env) == 0),
        Expr::Bin(op, a, b) => {
            let a = eval(a, env);
            // && and || short-circuit, as in C++.
            match op {
                Op::Or => return i64::from(a != 0 || eval(b, env) != 0),
                Op::And => return i64::from(a != 0 && eval(b, env) != 0),
                _ => {}
            }
            let b = eval(b, env);
            i64::from(match op {
                Op::Eq => a == b,
                Op::Ne => a != b,
                Op::Lt => a < b,
                Op::Le => a <= b,
                Op::Gt => a > b,
                Op::Ge => a >= b,
                Op::Or | Op::And => unreachable!("handled above"),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Num(i64),
    Var(Var),
    Not,
    Op(Op),
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let two = b.get(i..i + 2);
        let (tok, len) = match (b[i], two) {
            (b' ' | b'\t', _) => {
                i += 1;
                continue;
            }
            (_, Some(b"||")) => (Token::Op(Op::Or), 2),
            (_, Some(b"&&")) => (Token::Op(Op::And), 2),
            (_, Some(b"==")) => (Token::Op(Op::Eq), 2),
            (_, Some(b"!=")) => (Token::Op(Op::Ne), 2),
            (_, Some(b"<=")) => (Token::Op(Op::Le), 2),
            (_, Some(b">=")) => (Token::Op(Op::Ge), 2),
            (b'<', _) => (Token::Op(Op::Lt), 1),
            (b'>', _) => (Token::Op(Op::Gt), 1),
            (b'!', _) => (Token::Not, 1),
            (b'(', _) => (Token::Open, 1),
            (b')', _) => (Token::Close, 1),
            (c, _) if c.is_ascii_alphanumeric() || c == b'_' => {
                let len = b[i..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                    .count();
                let word = &text[i..i + len];
                (word_token(word)?, len)
            }
            (c, _) => return Err(format!("unexpected character {:?}", char::from(c))),
        };
        out.push(tok);
        i += len;
    }
    Ok(out)
}

fn word_token(word: &str) -> Result<Token, String> {
    if word.starts_with(|c: char| c.is_ascii_digit()) {
        let n = match word.strip_prefix("0x").or(word.strip_prefix("0X")) {
            Some(hex) => i64::from_str_radix(hex, 16),
            None => word.parse(),
        };
        return n
            .map(Token::Num)
            .map_err(|_| format!("bad number {word:?}"));
    }
    let stage = |prefix: &str, max: u8| -> Option<u8> {
        let n: u8 = word.strip_prefix(prefix)?.parse().ok()?;
        (1..=max).contains(&n).then_some(n)
    };
    let var = match word {
        "V_NumPlayers" => Var::NumPlayers,
        "V_V1Present" => Var::V1Present,
        "V_Event" => Var::Event,
        "P_SID" => Var::SectionId,
        _ => match (stage("CC_Ep1_", 9), stage("CC_Ep2_", 5)) {
            (Some(n), _) => Var::Ep1Cleared(n),
            (_, Some(n)) => Var::Ep2Cleared(n),
            _ => return Err(format!("{word:?} is not something a GC game can check")),
        },
    };
    Ok(Token::Var(var))
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn peek_op(&self, ops: &[Op]) -> Option<Op> {
        match self.tokens.get(self.at) {
            Some(Token::Op(op)) if ops.contains(op) => Some(*op),
            _ => None,
        }
    }

    fn binary(
        &mut self,
        ops: &[Op],
        lower: fn(&mut Self) -> Result<Expr, String>,
    ) -> Result<Expr, String> {
        let mut e = lower(self)?;
        while let Some(op) = self.peek_op(ops) {
            self.at += 1;
            e = Expr::Bin(op, Box::new(e), Box::new(lower(self)?));
        }
        Ok(e)
    }

    fn or(&mut self) -> Result<Expr, String> {
        self.binary(&[Op::Or], Self::and)
    }

    fn and(&mut self) -> Result<Expr, String> {
        self.binary(&[Op::And], Self::compare)
    }

    fn compare(&mut self) -> Result<Expr, String> {
        self.binary(
            &[Op::Eq, Op::Ne, Op::Lt, Op::Le, Op::Gt, Op::Ge],
            Self::unary,
        )
    }

    fn unary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Not) => Ok(Expr::Not(Box::new(self.unary()?))),
            Some(Token::Num(n)) => Ok(Expr::Num(n)),
            Some(Token::Var(v)) => Ok(Expr::Var(v)),
            Some(Token::Open) => {
                let e = self.or()?;
                match self.next() {
                    Some(Token::Close) => Ok(e),
                    _ => Err("missing )".into()),
                }
            }
            Some(t) => Err(format!("unexpected {t:?}")),
            None => Err("ends too early".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(text: &str, env: Env) -> bool {
        Condition::parse(text).unwrap().holds(&env)
    }

    #[test]
    fn newserv_gc_conditions() {
        let solo = Env {
            num_players: 1,
            ..Env::default()
        };
        let pair = Env {
            num_players: 2,
            ..Env::default()
        };
        assert!(holds("!V_V1Present", solo));
        assert!(holds("V_NumPlayers == 1", solo) && !holds("V_NumPlayers == 1", pair));
        assert!(holds("V_NumPlayers <= 2 && V_Event == 0", pair));
        assert!(!holds("V_Event == 3", solo) && holds("V_Event != 3", solo));
        let valentine = Env { event: 3, ..solo };
        assert!(holds("V_Event == 3", valentine) && !holds("V_Event != 3", valentine));
        let cleared = Env {
            ep1_cleared: 0b101,
            ep2_cleared: 0b10000,
            ..Env::default()
        };
        assert!(
            holds("CC_Ep1_1", cleared) && !holds("CC_Ep1_2", cleared) && holds("CC_Ep1_3", cleared)
        );
        assert!(holds("CC_Ep2_5", cleared) && !holds("CC_Ep2_4", cleared));
        assert!(holds(
            "(CC_Ep1_2 || V_NumPlayers > 0x1) && !(P_SID != 0)",
            pair
        ));
        assert!(holds("1 || V_NumPlayers", solo));
    }

    #[test]
    fn unknown_or_malformed_conditions_are_refused() {
        for bad in [
            "",
            "F_0169",
            "T_MyCustomQuest",
            "CC_Ep1_10",
            "CC_Ep2_0",
            "V_NumPlayers ==",
            "(V_Event",
            "V_Event)",
            "V_Event = 1",
            "a + 1",
            "0xZZ",
            "!",
        ] {
            assert!(Condition::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Condition::parse(&"!".repeat(300)).is_err(), "too long");
    }
}
