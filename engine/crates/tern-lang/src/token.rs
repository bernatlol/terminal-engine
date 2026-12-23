//! Tokens produced by the lexer.

use crate::ast::{BinOp, Span};

#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub tok: Tok,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Newline,
    Indent,
    Dedent,
    /// End of the file.
    End,
    /// The lexer stopped here; the diagnostic is kept apart.
    Error,
    Name(String),
    Kw(Kw),
    /// At most 2^63, so that `-9223372036854775808` can be written.
    Int(u64),
    Float(f64),
    Str(String),
    FStringStart,
    FStringMiddle(String),
    FStringEnd,
    Op(Op),
    /// An augmented assignment operator such as `+=`.
    Aug(BinOp),
}

macro_rules! keywords {
    ($($name:ident = $text:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Kw { $($name),* }

        impl Kw {
            pub fn from_word(word: &str) -> Option<Kw> {
                match word {
                    $($text => Some(Kw::$name),)*
                    _ => None,
                }
            }

            pub fn text(self) -> &'static str {
                match self { $(Kw::$name => $text),* }
            }
        }
    };
}

keywords! {
    False = "False", None = "None", True = "True", And = "and", As = "as", Assert = "assert",
    Async = "async", Await = "await", Break = "break", Class = "class", Continue = "continue",
    Def = "def", Del = "del", Elif = "elif", Else = "else", Except = "except", Finally = "finally",
    For = "for", From = "from", Global = "global", If = "if", Import = "import", In = "in", Is = "is",
    Lambda = "lambda", Nonlocal = "nonlocal", Not = "not", Or = "or", Pass = "pass",
    Raise = "raise", Return = "return", Try = "try", While = "while", With = "with", Yield = "yield",
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Colon,
    Comma,
    Semi,
    Dot,
    Ellipsis,
    Arrow,
    Walrus,
    Assign,
    Eq,
    NotEq,
    Lt,
    Gt,
    LtE,
    GtE,
    Plus,
    Minus,
    Star,
    Slash,
    DoubleSlash,
    Percent,
    DoubleStar,
    At,
    Amp,
    Pipe,
    Caret,
    Tilde,
    LShift,
    RShift,
    /// Only meaningful before the conversion of an f-string field.
    Bang,
}
