//! Valid programs. Each one is formatted from the tree alone (the source is discarded), so the
//! expected text shows how it was understood: literals by value and only the needed parentheses.

use tern_lang::{Module, format_module, parse};

#[track_caller]
fn check(source: &str, expected: &str) {
    let module = parse(source, "test.tern").unwrap_or_else(|e| panic!("{}", e[0].render(source)));
    let generated = Module {
        source: String::new(),
        comments: Vec::new(),
        blank_lines: Vec::new(),
        ..module.clone()
    };
    let text = format_module(&generated);
    assert_eq!(text.trim_end(), expected);
    let again = parse(&text, "test.tern").unwrap_or_else(|e| panic!("{}", e[0].render(&text)));
    assert_eq!(again, module, "the formatted text means something else");
}

macro_rules! parses {
    ($($name:ident: $source:expr => $expected:expr;)*) => {
        $( #[test] fn $name() { check($source, $expected); } )*
    };
}

parses! {
    // Literals
    int_decimal: "1_000_000" => "1000000";
    int_hex: "0x1F" => "31";
    int_octal: "0o17" => "15";
    int_binary: "0b101" => "5";
    int_largest: "9223372036854775807" => "9223372036854775807";
    int_smallest: "-9223372036854775808" => "-9223372036854775808";
    int_smallest_as_base: "(-9223372036854775808) ** 2" => "(-9223372036854775808) ** 2";
    float_simple: "1.5" => "1.5";
    float_leading_dot: ".5" => "0.5";
    float_trailing_dot: "1." => "1.0";
    float_exponent: "1e-3" => "0.001";
    float_underscore: "1_000.5" => "1000.5";
    float_huge: "1e400" => "1e999";
    constants: "True, False, None" => "True, False, None";
    string_single: "'a'" => "\"a\"";
    string_with_quote: "'say \"hi\"'" => "'say \"hi\"'";
    string_triple: "\"\"\"a\nb\"\"\"" => "\"a\\nb\"";
    string_escapes: r#""\x41\u00e9\101\t""# => r#""AéA\t""#;
    string_unknown_escape: r#""\d""# => r#""\\d""#;
    string_line_continuation: "\"a\\\nb\"" => "\"ab\"";
    string_raw: r#"r"\n""# => r#""\\n""#;
    string_concatenated: "'a' \"b\" '''c'''" => "\"abc\"";
    string_crlf_inside: "'''a\r\nb'''" => "\"a\\nb\"";

    // f-strings
    fstring_empty: "f''" => "f\"\"";
    fstring_field: "f'a {b} c'" => "f\"a {b} c\"";
    fstring_braces: "f'{{x}}'" => "f\"{{x}}\"";
    fstring_conversions: "f'{a!r}{b!s}'" => "f\"{a!r}{b!s}\"";
    fstring_spec: "f'{x:>8.2f}'" => "f\"{x:>8.2f}\"";
    fstring_empty_spec: "f'{x:}'" => "f\"{x:}\"";
    fstring_nested_spec: "f'{x:{w}.{p}f}'" => "f\"{x:{w}.{p}f}\"";
    fstring_walrus_like_spec: "f'{x:=^10}'" => "f\"{x:=^10}\"";
    fstring_not_equal: "f'{a!=b}'" => "f\"{a != b}\"";
    fstring_tuple: "f'{a,b}'" => "f\"{a, b}\"";
    fstring_dict: "f'{ {a: 1} }'" => "f\"{ {a: 1}}\"";
    fstring_lambda: "f'{(lambda: 1)}'" => "f\"{(lambda: 1)}\"";
    fstring_nested: "f'{f\"{a}\"}'" => "f\"{f\"{a}\"}\"";
    fstring_same_quotes: "f\"{a[\"k\"]}\"" => "f\"{a[\"k\"]}\"";
    fstring_concatenated: "'a' f'{b}' 'c'" => "f\"a{b}c\"";
    fstring_raw: r"rf'\d{a}'" => r#"f"\\d{a}""#;
    fstring_self_documenting: "f'{x=}'" => "f\"x={x!r}\"";
    fstring_self_documenting_spaces: "f'{x + 1 = }'" => "f\"x + 1 = {x + 1!r}\"";
    fstring_self_documenting_spec: "f'{x=:5}'" => "f\"x={x:5}\"";

    // Operators and precedence
    add_mul: "a + (b * c)" => "a + b * c";
    mul_add: "(a + b) * c" => "(a + b) * c";
    left_associative: "(a - b) - c" => "a - b - c";
    right_operand_kept: "a - (b - c)" => "a - (b - c)";
    power_right_associative: "a ** (b ** c)" => "a ** b ** c";
    power_left_kept: "(a ** b) ** c" => "(a ** b) ** c";
    minus_power: "-(a ** b)" => "-a ** b";
    power_negative: "a ** (-b)" => "a ** -b";
    negative_base: "(-a) ** b" => "(-a) ** b";
    unary_chain: "- - + ~a" => "--+~a";
    shifts_and_bits: "(a | (b ^ (c & (d << e))))" => "a | b ^ c & d << e";
    bits_grouped: "((a | b) ^ c) & d" => "((a | b) ^ c) & d";
    matmul: "a @ b @ c" => "a @ b @ c";
    floor_and_mod: "a // b % c" => "a // b % c";
    not_comparison: "not (a == b)" => "not a == b";
    comparison_of_not: "(not a) == b" => "(not a) == b";
    bool_precedence: "a or (b and c)" => "a or b and c";
    bool_grouped: "(a or b) and c" => "(a or b) and c";
    bool_nested_same: "a or (b or c)" => "a or (b or c)";
    chain: "0 < x <= 10" => "0 < x <= 10";
    chain_grouped: "(a < b) < c" => "(a < b) < c";
    membership: "a not in b" => "a not in b";
    identity: "a is not None" => "a is not None";
    conditional: "a if b else (c if d else e)" => "a if b else c if d else e";
    conditional_grouped: "(a if b else c) if d else e" => "(a if b else c) if d else e";
    lambda_in_conditional: "(lambda: a) if b else c" => "(lambda: a) if b else c";
    walrus_in_if: "if (n := f()):\n    pass" => "if n := f():\n    pass";
    walrus_statement: "(n := 1)" => "(n := 1)";
    await_power: "async def f():\n    (await a) ** 2" => "async def f():\n    await a ** 2";
    await_negated: "async def f():\n    -(await a)" => "async def f():\n    -await a";

    // Primaries
    attribute_chain: "a.b.c" => "a.b.c";
    attribute_of_int: "1 .real" => "(1).real";
    attribute_of_sum: "(a + b).c" => "(a + b).c";
    call_chain: "f(1)(2)[3].g()" => "f(1)(2)[3].g()";
    call_arguments: "f(a, *b, c=1, **d)" => "f(a, *b, c=1, **d)";
    call_star_after_keyword: "f(a=1, *b)" => "f(*b, a=1)";
    call_generator: "f((x for x in y))" => "f(x for x in y)";
    call_trailing_comma: "f(a,)" => "f(a)";
    subscript: "a[0]" => "a[0]";
    subscript_tuple: "a[(1, 2)]" => "a[1, 2]";
    subscript_single_tuple: "a[1,]" => "a[1,]";
    subscript_empty_tuple: "a[()]" => "a[()]";
    subscript_star: "a[*b]" => "a[*b,]";
    slice_full: "a[1:2:3]" => "a[1:2:3]";
    slice_empty: "a[:]" => "a[:]";
    slice_double_colon: "a[::]" => "a[:]";
    slice_reverse: "a[::-1]" => "a[::-1]";
    slice_several: "a[1:2, ::3, 4]" => "a[1:2, ::3, 4]";

    // Displays and comprehensions
    empty_tuple: "()" => "()";
    single_tuple: "(1,)" => "1,";
    nested_tuple: "((1, 2), 3)" => "(1, 2), 3";
    list_display: "[1, *a, 3,]" => "[1, *a, 3]";
    set_display: "{1, 2}" => "{1, 2}";
    dict_display: "{}, {a: 1, **b}" => "{}, {a: 1, **b}";
    list_comprehension: "[x for x in y if x if not x]" => "[x for x in y if x if not x]";
    set_comprehension: "{x for x in y}" => "{x for x in y}";
    dict_comprehension: "{k: v for k, v in d}" => "{k: v for k, v in d}";
    generator: "(x for x in y)" => "(x for x in y)";
    nested_for: "[x for a in b for x in a]" => "[x for a in b for x in a]";
    async_comprehension: "async def f():\n    [x async for x in y]" =>
        "async def f():\n    [x async for x in y]";

    // Assignment
    assign_chain: "a = b = 1" => "a = b = 1";
    assign_unpack: "(a, *b) = c" => "a, *b = c";
    assign_list: "[a, b] = c" => "[a, b] = c";
    assign_targets: "a.b = c[0] = 1" => "a.b = c[0] = 1";
    augmented: "a += 1; b **= 2; c //= 3; d >>= 1; e @= f" =>
        "a += 1\nb **= 2\nc //= 3\nd >>= 1\ne @= f";
    annotated: "a: int = 1" => "a: int = 1";
    annotated_bare: "a: list[int]" => "a: list[int]";
    annotated_parenthesized: "(a): int" => "(a): int";
    delete: "del a, (b, c), d[0]" => "del a, (b, c), d[0]";

    // Simple statements
    pass_and_semicolons: "pass;" => "pass";
    assertion: "assert x, 'no'" => "assert x, \"no\"";
    raise_from: "raise A() from None" => "raise A() from None";
    raise_bare: "raise" => "raise";
    global_names: "global a, b" => "global a, b";
    import_dotted: "import a.b.c as d, e" => "import a.b.c as d, e";
    import_from: "from a.b import (c as d, e,)" => "from a.b import c as d, e";
    import_relative: "from .. import x" => "from .. import x";
    import_relative_dots: "from ...a import x" => "from ...a import x";
    soft_keywords: "match = case = type = _ = 1" => "match = case = type = _ = 1";

    // Compound statements
    if_elif_else: "if a: b\nelif c: d\nelse: e" => "if a:\n    b\nelif c:\n    d\nelse:\n    e";
    while_else: "while a:\n    break\nelse:\n    b" => "while a:\n    break\nelse:\n    b";
    for_tuple: "for (a, b) in c:\n    continue" => "for a, b in c:\n    continue";
    try_all: "try:\n    a\nexcept (B, C) as d:\n    e\nexcept:\n    f\nelse:\n    g\nfinally:\n    h" =>
        "try:\n    a\nexcept (B, C) as d:\n    e\nexcept:\n    f\nelse:\n    g\nfinally:\n    h";
    with_parenthesized: "with (a as b, c as d,):\n    pass" => "with a as b, c as d:\n    pass";
    async_statements: "async def f():\n    async with a:\n        pass\n    async for b in c:\n        pass" =>
        "async def f():\n    async with a:\n        pass\n    async for b in c:\n        pass";

    // Functions and classes
    function_parameters: "def f(a, b=1, /, c=2, *d, e, f: int = 3, **g) -> int:\n    return a" =>
        "def f(a, b=1, /, c=2, *d, e, f: int = 3, **g) -> int:\n    return a";
    keyword_only: "def f(*, a, b=1): pass" => "def f(*, a, b=1):\n    pass";
    positional_only: "def f(a, /): pass" => "def f(a, /):\n    pass";
    decorators: "@a\n@b.c(d)\ndef f(): pass" => "@a\n@b.c(d)\ndef f():\n    pass";
    class_empty_parentheses: "class A(): pass" => "class A:\n    pass";
    class_base: "class A(b.B,): pass" => "class A(b.B):\n    pass";
    class_super: "class A(B):\n    def f(self):\n        super().f()" =>
        "class A(B):\n    def f(self):\n        super().f()";
    lambda_parameters: "lambda a, b=1, *c, d, **e: a" => "lambda a, b=1, *c, d, **e: a";
    lambda_empty: "lambda: ()" => "lambda: ()";
    yields: "def f():\n    yield\n    x = yield a, b\n    yield from c\n    d((yield))" =>
        "def f():\n    yield\n    x = yield a, b\n    yield from c\n    d((yield))";

    // Layout
    bracket_joining: "f(a,\n  b,\n)" => "f(a, b)";
    backslash_joining: "a = 1 + \\\n    2" => "a = 1 + 2";
    tabs: "if a:\n\tb\n\tif c:\n\t\td" => "if a:\n    b\n    if c:\n        d";
    blank_and_comment_lines: "\n# c\n\n    # d\nif a:\n\n  # e\n    b\n" => "if a:\n    b";
    no_final_newline: "if a:\n    b" => "if a:\n    b";
    unicode_names: "año = π" => "año = π";
    normalized_names: "ﬁn = nº" => "fin = no";
}
