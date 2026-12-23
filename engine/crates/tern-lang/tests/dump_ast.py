"""Writes CPython's syntax tree in the canonical form of `tern_lang::dump_module`.

Used by the differential tests:

    python -I dump_ast.py FILE...    one dump per file, each after a line "=== N"
    python -I dump_ast.py --reject   reads sources separated by U+0001 from stdin and prints, for each,
                                     "1" if CPython refuses to compile it and "0" otherwise
"""

import ast
import struct
import sys
import warnings

SYMBOLS = {
    ast.Add: "+", ast.Sub: "-", ast.Mult: "*", ast.MatMult: "@", ast.Div: "/",
    ast.FloorDiv: "//", ast.Mod: "%", ast.Pow: "**", ast.LShift: "<<", ast.RShift: ">>",
    ast.BitOr: "|", ast.BitXor: "^", ast.BitAnd: "&", ast.Not: "not", ast.USub: "-",
    ast.UAdd: "+", ast.Invert: "~", ast.And: "and", ast.Or: "or", ast.Eq: "==",
    ast.NotEq: "!=", ast.Lt: "<", ast.LtE: "<=", ast.Gt: ">", ast.GtE: ">=", ast.Is: "is",
    ast.IsNot: "is not", ast.In: "in", ast.NotIn: "not in",
}


def string(text):
    out = []
    for c in text:
        if " " <= c <= "~" and c not in '"\\':
            out.append(c)
        else:
            out.append("\\%x;" % ord(c))
    return '"%s"' % "".join(out)


def optional_string(text):
    return "-" if text is None else string(text)


def flag(value):
    return "1" if value else "0"


def position(node):
    return "@%d:%d-%d:%d" % (node.lineno, node.col_offset, node.end_lineno, node.end_col_offset)


def node(name, at, *fields):
    head = name + (position(at) if at is not None else "")
    return "(%s)" % " ".join([head, *fields])


def items(values):
    return "[%s]" % "".join(" " + v for v in values)


def statements(body):
    return "[%s]" % "".join("\n" + statement(s) for s in body)


def expressions(values):
    return items(expression(v) for v in values)


def optional(value):
    return "-" if value is None else expression(value)


def alias(a):
    return node("alias", a, string(a.name), optional_string(a.asname))


def handler(h):
    return "\n" + node("except", h, optional(h.type), optional_string(h.name), statements(h.body))


def arg(a):
    if a is None:
        return "-"
    return node("arg", a, string(a.arg), optional(a.annotation))


def arguments(a):
    return node(
        "args", None,
        items(map(arg, a.posonlyargs)), items(map(arg, a.args)), arg(a.vararg),
        items(map(arg, a.kwonlyargs)), items(map(optional, a.kw_defaults)), arg(a.kwarg),
        expressions(a.defaults),
    )


def generators(values):
    return items(
        node("comp", None, expression(g.target), expression(g.iter), expressions(g.ifs),
             flag(g.is_async))
        for g in values
    )


def parts(values):
    """The values of a JoinedStr, with literal pieces merged."""
    out = []
    text = ""
    for value in values:
        if isinstance(value, ast.Constant):
            text += value.value
            continue
        if text:
            out.append(node("Lit", None, string(text)))
            text = ""
        conversion = "-" if value.conversion == -1 else chr(value.conversion)
        spec = "-" if value.format_spec is None else parts(value.format_spec.values)
        out.append(node("Value", None, expression(value.value), conversion, spec))
    if text:
        out.append(node("Lit", None, string(text)))
    return items(out)


def constant(e):
    value = e.value
    if value is None or value is True or value is False:
        return node(str(value), e)
    if isinstance(value, int):
        return node("Int", e, str(value))
    if isinstance(value, float):
        return node("Float", e, struct.pack(">d", value).hex())
    if isinstance(value, str):
        return node("Str", e, string(value))
    return node("Unsupported", e, type(value).__name__)


def expression(e):
    name = type(e).__name__
    if isinstance(e, ast.Constant):
        return constant(e)
    if isinstance(e, ast.JoinedStr):
        return node(name, e, parts(e.values))
    if isinstance(e, ast.Name):
        return node(name, e, string(e.id))
    if isinstance(e, (ast.Tuple, ast.List, ast.Set)):
        return node(name, e, expressions(e.elts))
    if isinstance(e, ast.Dict):
        return node(name, e, items(map(optional, e.keys)), expressions(e.values))
    if isinstance(e, (ast.ListComp, ast.SetComp, ast.GeneratorExp)):
        return node(name, e, expression(e.elt), generators(e.generators))
    if isinstance(e, ast.DictComp):
        return node(name, e, expression(e.key), expression(e.value), generators(e.generators))
    if isinstance(e, ast.BinOp):
        return node(name, e, expression(e.left), SYMBOLS[type(e.op)], expression(e.right))
    if isinstance(e, ast.UnaryOp):
        # Tern folds the one literal that only fits in 64 bits once negated.
        if (isinstance(e.op, ast.USub) and isinstance(e.operand, ast.Constant)
                and type(e.operand.value) is int and e.operand.value == 2 ** 63):
            return node("Int", e, str(-e.operand.value))
        return node(name, e, SYMBOLS[type(e.op)], expression(e.operand))
    if isinstance(e, ast.BoolOp):
        return node(name, e, SYMBOLS[type(e.op)], expressions(e.values))
    if isinstance(e, ast.Compare):
        return node(name, e, expression(e.left),
                    items(string(SYMBOLS[type(op)]) for op in e.ops), expressions(e.comparators))
    if isinstance(e, ast.IfExp):
        return node(name, e, expression(e.test), expression(e.body), expression(e.orelse))
    if isinstance(e, ast.Lambda):
        return node(name, e, arguments(e.args), expression(e.body))
    if isinstance(e, ast.NamedExpr):
        return node(name, e, expression(e.target), expression(e.value))
    if isinstance(e, ast.Attribute):
        return node(name, e, expression(e.value), string(e.attr))
    if isinstance(e, ast.Subscript):
        return node(name, e, expression(e.value), expression(e.slice))
    if isinstance(e, ast.Slice):
        return node(name, e, optional(e.lower), optional(e.upper), optional(e.step))
    if isinstance(e, (ast.Starred, ast.Await, ast.YieldFrom)):
        return node(name, e, expression(e.value))
    if isinstance(e, ast.Call):
        keywords = items(
            node("kw", k, optional_string(k.arg), expression(k.value)) for k in e.keywords
        )
        return node(name, e, expression(e.func), expressions(e.args), keywords)
    if isinstance(e, ast.Yield):
        return node(name, e, optional(e.value))
    return node("Unsupported", e, name)


def statement(s):
    name = type(s).__name__
    if isinstance(s, ast.Expr):
        return node(name, s, expression(s.value))
    if isinstance(s, ast.Assign):
        return node(name, s, expressions(s.targets), expression(s.value))
    if isinstance(s, ast.AugAssign):
        return node(name, s, expression(s.target), SYMBOLS[type(s.op)], expression(s.value))
    if isinstance(s, ast.AnnAssign):
        return node(name, s, expression(s.target), expression(s.annotation), optional(s.value),
                    flag(s.simple))
    if isinstance(s, ast.Return):
        return node(name, s, optional(s.value))
    if isinstance(s, ast.Delete):
        return node(name, s, expressions(s.targets))
    if isinstance(s, (ast.Pass, ast.Break, ast.Continue)):
        return node(name, s)
    if isinstance(s, (ast.If, ast.While)):
        return node(name, s, expression(s.test), statements(s.body), statements(s.orelse))
    if isinstance(s, (ast.For, ast.AsyncFor)):
        return node("For", s, flag(isinstance(s, ast.AsyncFor)), expression(s.target),
                    expression(s.iter), statements(s.body), statements(s.orelse))
    if isinstance(s, (ast.With, ast.AsyncWith)):
        with_items = items(
            node("item", None, expression(i.context_expr), optional(i.optional_vars))
            for i in s.items
        )
        return node("With", s, flag(isinstance(s, ast.AsyncWith)), with_items, statements(s.body))
    if isinstance(s, ast.Raise):
        return node(name, s, optional(s.exc), optional(s.cause))
    if isinstance(s, ast.Try):
        handlers = "[%s]" % "".join(map(handler, s.handlers))
        return node(name, s, statements(s.body), handlers, statements(s.orelse),
                    statements(s.finalbody))
    if isinstance(s, ast.Assert):
        return node(name, s, expression(s.test), optional(s.msg))
    if isinstance(s, ast.Import):
        return node(name, s, items(map(alias, s.names)))
    if isinstance(s, ast.ImportFrom):
        return node(name, s, optional_string(s.module), str(s.level), items(map(alias, s.names)))
    if isinstance(s, (ast.Global, ast.Nonlocal)):
        return node(name, s, items(map(string, s.names)))
    if isinstance(s, (ast.FunctionDef, ast.AsyncFunctionDef)):
        return node("FunctionDef", s, flag(isinstance(s, ast.AsyncFunctionDef)), string(s.name),
                    arguments(s.args), statements(s.body), expressions(s.decorator_list),
                    optional(s.returns))
    if isinstance(s, ast.ClassDef):
        base = s.bases[0] if len(s.bases) == 1 else None
        return node(name, s, string(s.name), optional(base), statements(s.body),
                    expressions(s.decorator_list))
    return node("Unsupported", s, name)


def refused(source):
    try:
        compile(source, "<case>", "exec", dont_inherit=True)
    except (SyntaxError, ValueError, OverflowError, RecursionError, MemoryError):
        return "1"
    return "0"


def main(arguments_):
    warnings.simplefilter("ignore")
    sys.setrecursionlimit(20000)
    out = sys.stdout
    if arguments_ == ["--reject"]:
        for source in sys.stdin.buffer.read().split(b"\x01"):
            out.write(refused(source.decode("utf-8")) + "\n")
        return
    if arguments_[:1] == ["--list"]:
        with open(arguments_[1], encoding="utf-8") as listing:
            arguments_ = listing.read().splitlines()
    for number, path in enumerate(arguments_):
        out.write("=== %d\n" % number)
        # Universal newlines, and the byte order mark is dropped.
        with open(path, encoding="utf-8-sig") as file:
            source = file.read()
        try:
            tree = ast.parse(source)
        except (SyntaxError, ValueError, RecursionError, MemoryError) as error:
            out.write("SyntaxError: %s\n" % error)
            continue
        out.write("(Module %s)\n" % statements(tree.body))


if __name__ == "__main__":
    main(sys.argv[1:])
