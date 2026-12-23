//! Invalid programs: the message and the position of the first error. CPython must reject them too,
//! except the ones marked `Accepts`, which are Python that Tern leaves out.

mod common;

use tern_lang::{DiagnosticKind, parse};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Python {
    Rejects,
    Accepts,
}

#[track_caller]
fn check(source: &str, message: &str, position: (u32, u32)) {
    let errors = parse(source, "test.tern").expect_err("this program is not valid");
    let error = &errors[0];
    assert!(
        error.message.contains(message),
        "expected a message with {message:?}, got:\n{}",
        error.render(source)
    );
    assert_eq!(
        (error.line, error.column),
        position,
        "position:\n{}",
        error.render(source)
    );
}

macro_rules! rejects {
    ($($name:ident: $python:ident, $source:expr => $message:expr, $position:expr;)*) => {
        $( #[test] fn $name() { check($source, $message, $position); } )*

        const CASES: &[(&str, &str, Python)] =
            &[$((stringify!($name), $source, Python::$python)),*];
    };
}

rejects! {
    // Strings and characters
    unterminated_string: Rejects, "x = \"abc" => "unterminated string literal", (1, 5);
    unterminated_at_newline: Rejects, "x = 'a\nb'" => "unterminated string literal", (1, 5);
    unterminated_triple: Rejects, "x = \"\"\"abc\n\n" => "unterminated triple-quoted string literal", (1, 5);
    unterminated_fstring: Rejects, "x = f\"abc" => "unterminated f-string literal", (1, 5);
    truncated_hex_escape: Rejects, r#"x = "\x4""# => r"truncated \xXX escape", (1, 6);
    truncated_unicode_escape: Rejects, r#"x = "\u12""# => r"truncated \uXXXX escape", (1, 6);
    escape_out_of_range: Rejects, r#"x = "\U00110000""# => "illegal Unicode character", (1, 6);
    surrogate_escape: Accepts, r#"x = "\ud800""# => "surrogate code points are not supported", (1, 6);
    named_escape: Accepts, r#"x = "\N{BULLET}""# => r"\N{...} escapes are not supported yet", (1, 6);
    bytes_literal: Accepts, "x = b\"a\"" => "bytes literals are not supported", (1, 5);
    raw_bytes_literal: Accepts, "x = rb'a'" => "bytes literals are not supported", (1, 5);
    u_prefix: Accepts, "x = u\"a\"" => "the 'u' string prefix is not supported", (1, 5);
    template_string: Accepts, "x = t\"{a}\"" => "t-strings", (1, 5);
    dollar_sign: Rejects, "x = 1 $ 2" => "invalid character '$' (U+0024)", (1, 7);
    smart_quotes: Rejects, "x = \u{201c}a\u{201d}" => "invalid character", (1, 5);
    non_breaking_space: Rejects, "x =\u{a0}1" => "invalid non-printable character U+00A0", (1, 4);
    null_byte: Rejects, "x = 1\0" => "cannot contain null bytes", (1, 6);
    junk_after_backslash: Rejects, "x = 1 \\ 2" => "unexpected character after line continuation", (1, 7);
    backslash_at_end: Rejects, "x = 1 \\\n" => "unexpected EOF while parsing", (2, 1);
    old_not_equal: Rejects, "a <> b" => "invalid syntax", (1, 3);

    // Brackets
    paren_never_closed: Rejects, "x = (1 + 2\ny = 3\n" => "'(' was never closed", (1, 5);
    bracket_never_closed: Rejects, "x = [1, 2," => "'[' was never closed", (1, 5);
    brace_never_closed: Rejects, "d = {1: 2" => "'{' was never closed", (1, 5);
    unmatched_close: Rejects, "x = 1)" => "unmatched ')'", (1, 6);
    wrong_close: Rejects, "x = (1]" => "']' does not match opening parenthesis '('", (1, 7);
    wrong_close_later_line: Rejects, "x = (1,\n2]" => "'(' on line 1", (2, 2);

    // Numbers
    leading_zeros: Rejects, "x = 012" => "leading zeros", (1, 5);
    digits_then_letters: Rejects, "x = 12abc" => "invalid decimal literal", (1, 5);
    double_underscore: Rejects, "x = 1__000" => "invalid decimal literal", (1, 5);
    trailing_underscore: Rejects, "x = 100_" => "invalid decimal literal", (1, 5);
    empty_hex: Rejects, "x = 0x" => "invalid hexadecimal literal", (1, 5);
    bad_octal: Rejects, "x = 0o8" => "invalid octal literal", (1, 5);
    bad_binary: Rejects, "x = 0b12" => "invalid binary literal", (1, 5);
    int_too_large: Accepts, "x = 9223372036854775808" => "integer literal is too large", (1, 5);
    hex_too_large: Accepts, "x = 0xFFFFFFFFFFFFFFFF" => "integer literal is too large", (1, 5);
    huge_int: Accepts, "x = 99999999999999999999999999" => "integer literal is too large", (1, 5);
    complex_number: Accepts, "x = 1j" => "complex numbers are not supported", (1, 5);

    // Indentation
    unexpected_indent: Rejects, "x = 1\n    y = 2\n" => "unexpected indent", (2, 1);
    block_after_if: Rejects, "if x:\ny = 1\n" => "expected an indented block after 'if' statement on line 1", (2, 1);
    block_after_def: Rejects, "def f():\n" => "after function definition on line 1", (2, 1);
    block_after_class: Rejects, "class A:\n\nx = 1" => "after class definition on line 1", (3, 1);
    block_after_else: Rejects, "if a:\n    b\nelse:\nc" => "after 'else' statement on line 3", (4, 1);
    block_after_elif: Rejects, "if a:\n    b\nelif c:\nd" => "after 'elif' statement on line 3", (4, 1);
    block_after_for: Rejects, "for a in b:\nc" => "after 'for' statement on line 1", (2, 1);
    block_after_while: Rejects, "while a:\nb" => "after 'while' statement on line 1", (2, 1);
    block_after_try: Rejects, "try:\nb" => "after 'try' statement on line 1", (2, 1);
    block_after_except: Rejects, "try:\n    a\nexcept E:\nb" => "after 'except' statement on line 3", (4, 1);
    block_after_finally: Rejects, "try:\n    a\nfinally:\nb" => "after 'finally' statement on line 3", (4, 1);
    block_after_with: Rejects, "with a:\nb" => "after 'with' statement on line 1", (2, 1);
    dedent_to_nowhere: Rejects, "if x:\n        a\n    b\n" => "unindent does not match", (3, 1);
    tab_after_spaces: Rejects, "if x:\n    a\n\tb\n" => "inconsistent use of tabs and spaces", (3, 1);
    spaces_after_tab: Rejects, "if x:\n\ta\n        b\n" => "inconsistent use of tabs and spaces", (3, 1);

    // Headers of compound statements
    if_without_colon: Rejects, "if x\n    y" => "expected ':'", (1, 5);
    def_without_colon: Rejects, "def f()\n    pass" => "expected ':'", (1, 8);
    class_without_colon: Rejects, "class A\n    pass" => "expected ':'", (1, 8);
    while_without_colon: Rejects, "while x\n    pass" => "expected ':'", (1, 8);
    for_without_colon: Rejects, "for x in y\n    pass" => "expected ':'", (1, 11);
    else_without_colon: Rejects, "if a:\n    b\nelse\n    c" => "expected ':'", (3, 5);
    assignment_as_condition: Rejects, "if x = 1:\n    pass" => "Maybe you meant '=='", (1, 6);
    assignment_as_loop_condition: Rejects, "while x = 1:\n    pass" => "Maybe you meant '=='", (1, 9);
    else_if: Rejects, "if a:\n    b\nelse if c:\n    d" => "expected ':'", (3, 6);
    for_without_in: Rejects, "for x y:\n    pass" => "'in' expected after for-loop variables", (1, 7);
    stray_else: Rejects, "else:\n    pass" => "invalid syntax", (1, 1);
    compound_after_colon: Rejects, "if a: if b: c" => "invalid syntax", (1, 7);

    // Assignment and deletion targets
    assign_to_call: Rejects, "f() = 1" => "cannot assign to function call here. Maybe you meant '=='", (1, 1);
    assign_to_literal: Rejects, "1 = x" => "cannot assign to literal", (1, 1);
    assign_to_true: Rejects, "True = 1" => "cannot assign to True", (1, 1);
    assign_to_none: Rejects, "None = 1" => "cannot assign to None", (1, 1);
    assign_to_sum: Rejects, "a + b = 1" => "cannot assign to expression", (1, 1);
    assign_to_comparison: Rejects, "a == b = 1" => "cannot assign to comparison", (1, 1);
    assign_to_fstring: Rejects, "f\"{a}\" = 1" => "cannot assign to f-string expression", (1, 1);
    assign_to_item_of_tuple: Rejects, "a, f() = 1, 2" => "cannot assign to function call", (1, 4);
    assign_to_nested_literal: Rejects, "a, (b, 1) = c" => "cannot assign to literal", (1, 8);
    two_starred_targets: Rejects, "*a, *b = c" => "multiple starred expressions", (1, 5);
    lone_starred_target: Rejects, "*a = b" => "must be in a list or tuple", (1, 1);
    starred_value: Rejects, "x = *a" => "can't use starred expression here", (1, 5);
    starred_statement: Rejects, "*a" => "can't use starred expression here", (1, 1);
    starred_in_parentheses: Rejects, "x = (*a)" => "can't use starred expression here", (1, 6);
    augmented_tuple: Rejects, "a, b += 1" => "'tuple' is an illegal expression for augmented assignment", (1, 1);
    augmented_call: Rejects, "f() += 1" => "'function call' is an illegal expression", (1, 1);
    annotated_tuple: Rejects, "a, b: int" => "only single target (not tuple) can be annotated", (1, 1);
    annotated_list: Rejects, "[a]: int" => "only single target (not list) can be annotated", (1, 1);
    annotated_call: Rejects, "f(): int" => "illegal target for annotation", (1, 1);
    assign_to_yield: Rejects, "def f():\n    (yield) = 1" => "assignment to yield expression not possible", (2, 6);
    delete_call: Rejects, "del f()" => "cannot delete function call", (1, 5);
    delete_literal: Rejects, "del 1" => "cannot delete literal", (1, 5);
    delete_starred: Rejects, "del *a" => "cannot delete starred", (1, 5);
    loop_over_call: Rejects, "for f() in x:\n    pass" => "cannot assign to function call", (1, 5);
    with_into_call: Rejects, "with a as f():\n    pass" => "cannot assign to function call", (1, 11);
    keyword_as_name: Rejects, "class = 1" => "invalid syntax", (1, 7);
    keyword_as_function_name: Rejects, "def pass():\n    pass" => "invalid syntax", (1, 5);

    // Expressions
    walrus_as_statement: Rejects, "x := 1" => "invalid syntax", (1, 3);
    walrus_on_attribute: Rejects, "(a.b := 1)" => "cannot use assignment expressions with attribute", (1, 2);
    walrus_on_item: Rejects, "(a[0] := 1)" => "cannot use assignment expressions with subscript", (1, 2);
    walrus_as_value: Rejects, "a = b := 1" => "invalid syntax", (1, 7);
    walrus_as_dict_key: Rejects, "{x := 1: 2}" => "invalid syntax", (1, 8);
    walrus_as_keyword_value: Rejects, "f(a=x := 1)" => "invalid syntax", (1, 7);
    print_statement: Rejects, "print \"hi\"" => "Missing parentheses in call to 'print'", (1, 7);
    list_without_comma: Rejects, "[1 2]" => "Perhaps you forgot a comma?", (1, 4);
    call_without_comma: Rejects, "f(a b)" => "Perhaps you forgot a comma?", (1, 5);
    empty_subscript: Rejects, "a[]" => "invalid syntax", (1, 3);
    missing_operand: Rejects, "x = 1 +" => "invalid syntax", (1, 8);
    two_operators: Rejects, "x = 1 * / 2" => "invalid syntax", (1, 9);
    bang_as_not: Rejects, "if !a:\n    pass" => "invalid syntax", (1, 4);
    double_ampersand: Rejects, "a && b" => "invalid syntax", (1, 4);
    double_semicolon: Rejects, "a;;b" => "invalid syntax", (1, 3);
    not_after_comparison: Rejects, "a == not b" => "invalid syntax", (1, 6);
    double_await: Rejects, "async def f():\n    await await a" => "invalid syntax", (2, 11);
    else_missing: Rejects, "x = a if b" => "expected 'else' after 'if' expression", (1, 11);
    starred_comprehension: Rejects, "[*a for a in b]" => "iterable unpacking cannot be used in comprehension", (1, 2);
    unpacked_dict_comprehension: Rejects, "{**a for a in b}" => "dict unpacking cannot be used", (1, 4);
    bare_tuple_comprehension: Rejects, "[a, b for a in c]" => "did you forget parentheses", (1, 2);
    dict_missing_value: Rejects, "{a: 1, b}" => "':' expected after dictionary key", (1, 9);

    // Calls
    positional_after_keyword: Rejects, "f(a=1, b)" => "positional argument follows keyword argument", (1, 8);
    positional_after_mapping: Rejects, "f(**a, b)" => "follows keyword argument unpacking", (1, 8);
    iterable_after_mapping: Rejects, "f(**a, *b)" => "iterable argument unpacking follows", (1, 8);
    repeated_keyword: Rejects, "f(a=1, a=2)" => "keyword argument repeated: a", (1, 8);
    keyword_is_expression: Rejects, "f(a.b=1)" => "expression cannot contain assignment", (1, 3);
    generator_before_argument: Rejects, "f(x for x in y, 1)" => "Generator expression must be parenthesized", (1, 3);
    generator_after_argument: Rejects, "f(1, x for x in y)" => "Generator expression must be parenthesized", (1, 6);
    generator_trailing_comma: Rejects, "f(x for x in y,)" => "Generator expression must be parenthesized", (1, 3);

    // Imports and decorators
    import_star: Accepts, "from a import *" => "'from ... import *' is not supported", (1, 15);
    import_trailing_comma: Rejects, "from a import b," => "trailing comma not allowed", (1, 17);
    import_nothing: Rejects, "from a import" => "invalid syntax", (1, 14);
    from_without_import: Rejects, "from a" => "invalid syntax", (1, 7);
    decorated_assignment: Rejects, "@a\nx = 1" => "invalid syntax", (2, 1);
    async_assignment: Rejects, "async x = 1" => "invalid syntax", (1, 7);

    // Parameters
    default_before_required: Rejects, "def f(a=1, b):\n    pass" => "parameter without a default follows", (1, 12);
    duplicate_parameter: Rejects, "def f(a, a):\n    pass" => "duplicate argument 'a'", (1, 10);
    duplicate_lambda_parameter: Rejects, "lambda x, x: 1" => "duplicate argument 'x'", (1, 11);
    bare_star_alone: Rejects, "def f(*):\n    pass" => "named arguments must follow bare *", (1, 7);
    bare_star_then_kwargs: Rejects, "def f(*, **k):\n    pass" => "named arguments must follow bare *", (1, 7);
    two_stars: Rejects, "def f(*a, *b):\n    pass" => "* argument may appear only once", (1, 11);
    slash_first: Rejects, "def f(/, a):\n    pass" => "at least one argument must precede /", (1, 7);
    slash_twice: Rejects, "def f(a, /, /):\n    pass" => "/ may appear only once", (1, 13);
    slash_after_star: Rejects, "def f(*a, /):\n    pass" => "/ must be ahead of *", (1, 11);
    parameter_after_kwargs: Rejects, "def f(**k, a):\n    pass" => "arguments cannot follow var-keyword", (1, 12);
    vararg_default: Rejects, "def f(*a=1):\n    pass" => "var-positional argument cannot have default", (1, 9);
    kwarg_default: Rejects, "def f(**a=1):\n    pass" => "var-keyword argument cannot have default", (1, 10);
    default_missing: Rejects, "def f(a=):\n    pass" => "expected default value expression", (1, 9);

    // Exceptions
    except_without_parentheses: Accepts, "try:\n    a\nexcept A, B:\n    b" => "must be parenthesized", (3, 8);
    default_except_not_last: Rejects, "try:\n    a\nexcept:\n    b\nexcept E:\n    c" => "default 'except:' must be last", (3, 1);
    try_alone: Rejects, "try:\n    a\nx = 1" => "expected 'except' or 'finally' block", (3, 1);
    try_else_without_except: Rejects, "try:\n    a\nelse:\n    b" => "expected 'except' or 'finally' block", (3, 1);
    exception_group: Accepts, "try:\n    a\nexcept* E:\n    b" => "exception groups", (3, 7);

    // Python that Tern leaves out
    multiple_inheritance: Accepts, "class A:\n    pass\nclass B:\n    pass\nclass C(A, B):\n    pass" => "multiple inheritance is not supported", (5, 12);
    metaclass: Accepts, "class A(metaclass=type):\n    pass" => "metaclasses are not supported", (1, 9);
    class_keyword: Accepts, "class A(B, total=False):\n    pass" => "class keyword arguments", (1, 12);
    match_statement: Accepts, "match x:\n    case 1:\n        pass" => "match statements are not supported", (1, 1);
    match_call_subject: Accepts, "match f(x):\n    case _:\n        pass" => "match statements are not supported", (1, 1);
    type_statement: Accepts, "type Point = tuple" => "the 'type' statement is not supported", (1, 1);
    generic_function: Accepts, "def f[T](x: T):\n    pass" => "type parameters are not supported", (1, 6);
    generic_class: Accepts, "class A[T]:\n    pass" => "type parameters are not supported", (1, 8);
    ellipsis: Accepts, "def f(): ..." => "'...' (Ellipsis) is not supported", (1, 10);
    slots: Accepts, "class A:\n    __slots__ = ()" => "'__slots__' is not supported", (2, 5);
    getattribute: Accepts, "class A:\n    def __getattribute__(self, n):\n        pass" => "'__getattribute__' is not supported", (2, 5);
    super_with_arguments: Accepts, "class A(B):\n    def f(self):\n        super(A, self).f()" => "super() with arguments is not supported", (3, 9);
    ascii_conversion: Accepts, "f\"{a!a}\"" => "'!a' conversion is not supported", (1, 6);

    // f-strings
    field_empty: Rejects, "f\"{}\"" => "valid expression required before '}'", (1, 4);
    field_only_conversion: Rejects, "f\"{!r}\"" => "valid expression required before '!'", (1, 4);
    field_only_spec: Rejects, "f\"{:>5}\"" => "valid expression required before ':'", (1, 4);
    field_only_equals: Rejects, "f\"{=}\"" => "valid expression required before '='", (1, 4);
    single_closing_brace: Rejects, "f\"a}b\"" => "single '}' is not allowed", (1, 4);
    field_never_closed: Rejects, "f\"{a\"" => "f-string: expecting '}'", (1, 5);
    spec_never_closed: Rejects, "f\"{a:>5\"" => "f-string: expecting '}'", (1, 8);
    unknown_conversion: Rejects, "f\"{a!x}\"" => "invalid conversion character 'x'", (1, 6);
    spaced_conversion: Rejects, "f\"{a! r}\"" => "must come right after the exclamation mark", (1, 7);
    missing_conversion: Rejects, "f\"{a!}\"" => "missing conversion character", (1, 6);
    bare_lambda_field: Rejects, "f\"{lambda x: x}\"" => "lambda expressions are not allowed without parentheses", (1, 4);
    two_expressions_in_field: Rejects, "f\"{a b}\"" => "f-string: expecting '=', or '!', or ':', or '}'", (1, 6);
    starred_field: Rejects, "f\"{*a}\"" => "can't use starred expression here", (1, 4);
    fields_nested_too_deep: Rejects, "f\"{a:{b:{c:{d}}}}\"" => "nested too deeply", (1, 12);
    newline_in_spec: Rejects, "f\"{a:>\n}\"" => "newlines are not allowed in format specifiers", (1, 7);

    // Where statements may appear
    return_in_module: Rejects, "return 1" => "'return' outside function", (1, 1);
    return_in_class: Rejects, "class A:\n    return" => "'return' outside function", (2, 5);
    break_in_module: Rejects, "break" => "'break' outside loop", (1, 1);
    continue_in_if: Rejects, "if a:\n    continue" => "'continue' not properly in loop", (2, 5);
    break_in_inner_function: Rejects, "for a in b:\n    def f():\n        break" => "'break' outside loop", (3, 9);
    break_in_loop_else: Rejects, "for a in b:\n    pass\nelse:\n    break" => "'break' outside loop", (4, 5);
    yield_in_module: Rejects, "yield" => "'yield' outside function", (1, 1);
    yield_in_class: Rejects, "class A:\n    x = yield" => "'yield' outside function", (2, 9);
    yield_in_list_comprehension: Rejects, "def f():\n    [(yield) for a in b]" => "'yield' inside list comprehension", (2, 7);
    yield_in_generator: Rejects, "def f():\n    (a for a in b if (yield a))" => "'yield' inside generator expression", (2, 23);
    delegation_in_async: Rejects, "async def f():\n    yield from a" => "'yield from' inside async function", (2, 5);
    await_in_module: Rejects, "await a" => "'await' outside function", (1, 1);
    await_in_function: Rejects, "def f():\n    await a" => "'await' outside async function", (2, 5);
    await_in_lambda: Rejects, "async def f():\n    lambda: await a" => "'await' outside async function", (2, 13);
    async_for_outside: Rejects, "def f():\n    async for a in b:\n        pass" => "'async for' outside async function", (2, 5);
    async_with_outside: Rejects, "async with a:\n    pass" => "'async with' outside async function", (1, 1);
    async_comprehension_outside: Rejects, "def f():\n    [a async for a in b]" => "asynchronous comprehension outside", (2, 5);
    await_comprehension_in_function: Rejects, "def f():\n    [await x for x in y]" => "asynchronous comprehension outside of an asynchronous function", (2, 5);
    await_comprehension_in_module: Rejects, "[await x for x in y]" => "asynchronous comprehension outside of an asynchronous function", (1, 1);
    await_comprehension_nested: Rejects, "def f():\n    [[x for x in z if await x]\n     for z in y]" => "asynchronous comprehension outside of an asynchronous function", (2, 5);
    await_in_first_iterable: Rejects, "def f():\n    [x for x in await y]" => "'await' outside async function", (2, 17);
    await_in_lambda_in_comprehension: Rejects, "def f():\n    [lambda: (await x) for x in y]" => "'await' outside async function", (2, 15);
    value_in_async_generator: Rejects, "async def f():\n    yield 1\n    return 2" => "'return' with value in async generator", (3, 5);
    nonlocal_in_module: Rejects, "nonlocal a" => "nonlocal declaration not allowed at module level", (1, 1);
    walrus_rebinds_loop_variable: Rejects, "[i := 0 for i in a]" => "cannot rebind comprehension iteration variable 'i'", (1, 2);
    walrus_in_class_comprehension: Rejects, "class A:\n    [y := 1 for a in b]" => "cannot be used in a class body", (2, 6);
    walrus_in_iterable: Rejects, "[a for a in (b := c)]" => "comprehension iterable expression", (1, 14);
    walrus_in_lambda_in_iterable: Rejects, "[a for a in (lambda: (b := c))()]" => "comprehension iterable expression", (1, 23);
    walrus_rebinds_inside_lambda: Rejects, "[lambda: [x := 0 for x in a] for y in b]" => "cannot rebind comprehension iteration variable 'x'", (1, 11);
}

#[test]
fn cpython_rejects_them_too() {
    let Some(python) = common::python() else {
        return;
    };
    let sources: Vec<&str> = CASES.iter().map(|case| case.1).collect();
    let answer = common::run_dump_script(
        python,
        &["--reject".to_string()],
        sources.join("\u{1}").as_bytes(),
    );
    let answers: Vec<&str> = answer.lines().collect();
    assert_eq!(answers.len(), CASES.len());
    let wrong: Vec<&str> = CASES
        .iter()
        .zip(answers)
        .filter(|((_, _, python), answer)| *python == Python::Rejects && *answer != "1")
        .map(|((name, _, _), _)| *name)
        .collect();
    assert!(wrong.is_empty(), "CPython accepts these cases: {wrong:?}");
}

#[test]
fn reports_one_error_per_broken_statement() {
    let source = "x = (1 +)\ny = 2\nif y:\n    z = = 1\nw = 3\nf() = 4\n";
    let errors = parse(source, "test.tern").unwrap_err();
    let lines: Vec<u32> = errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, [1, 4, 6]);
}

#[test]
fn stops_after_twenty_errors() {
    let errors = parse(&"a b\n".repeat(100), "test.tern").unwrap_err();
    assert_eq!(errors.len(), 20);
}

#[test]
fn an_earlier_syntax_error_wins_over_a_later_lexical_one() {
    let errors = parse("x = = 1\ny = 'open\n", "test.tern").unwrap_err();
    assert_eq!((errors[0].line, errors.len()), (1, 2));
    assert!(errors[1].message.contains("unterminated string"));
}

#[test]
fn kinds_follow_python() {
    let kind = |source: &str| parse(source, "t").unwrap_err()[0].kind;
    assert_eq!(kind("x ="), DiagnosticKind::SyntaxError);
    assert_eq!(kind("  x"), DiagnosticKind::IndentationError);
    assert_eq!(kind("if a:\n\tb\n        c"), DiagnosticKind::TabError);
}

#[test]
fn renders_with_the_offending_text_underlined() {
    let source = "a = 1\nf() = 2\n";
    let error = &parse(source, "game.tern").unwrap_err()[0];
    assert_eq!(
        error.render(source),
        "SyntaxError: cannot assign to function call here. Maybe you meant '==' instead of '='?\n \
         --> game.tern:2:1\n  |\n2 | f() = 2\n  | ^^^\n"
    );
    assert_eq!(
        error.to_string(),
        "game.tern:2:1: SyntaxError: cannot assign to function call here. Maybe you meant '==' instead of '='?"
    );
}

#[test]
fn renders_help_tabs_and_wide_characters() {
    let source = "if a:\n\t中文 = b\"x\"\n";
    let error = &parse(source, "t").unwrap_err()[0];
    assert_eq!(error.column, 7);
    assert!(
        error
            .render(source)
            .contains("2 |     中文 = b\"x\"\n  |            ^\n"),
        "{}",
        error.render(source)
    );
    let source = "x = u'a'";
    let error = &parse(source, "t").unwrap_err()[0];
    assert!(
        error
            .render(source)
            .contains("= help: every string is already Unicode")
    );
}

#[test]
fn rendering_never_sends_control_characters_to_the_terminal() {
    let source = "x = '\u{1b}[31m' $\n";
    let report = parse(source, "t").unwrap_err()[0].render(source);
    assert!(!report.contains('\u{1b}'), "{report:?}");
}

#[test]
fn renders_very_long_lines_in_a_window() {
    let source = format!("x = [{}] $\n", "1, ".repeat(10_000));
    let report = parse(&source, "t").unwrap_err()[0].render(&source);
    assert!(report.len() < 1000, "{}", report.len());
    assert!(report.contains("..."));
}
