"""The arguments of a call, checked with the messages that Tern gives."""


def _plural(n):
    return "" if n == 1 else "s"


def bind(args, kwargs, function, positional, required=0, keyword_only=()):
    """One value per parameter, `None` for one that was left out; `required` of the first ones
    must be given."""
    parameters = tuple(positional) + tuple(keyword_only)
    missing = object()
    values = [missing] * len(parameters)
    taken = min(len(args), len(positional))
    values[:taken] = args[:taken]
    for name, value in kwargs.items():
        if name not in parameters:
            raise TypeError(f"{function}() got an unexpected keyword argument '{name}'")
        at = parameters.index(name)
        if values[at] is not missing:
            raise TypeError(f"{function}() got multiple values for argument '{name}'")
        values[at] = value
    if len(args) > len(positional):
        most = len(positional)
        if required == most:
            takes = f"{most} positional argument{_plural(most)}"
        else:
            takes = f"from {required} to {most} positional arguments"
        were = "was" if len(args) == 1 else "were"
        raise TypeError(f"{function}() takes {takes} but {len(args)} {were} given")
    absent = [f"'{positional[at]}'" for at in range(required) if values[at] is missing]
    if absent:
        if len(absent) == 1:
            names = absent[0]
        elif len(absent) == 2:
            names = f"{absent[0]} and {absent[1]}"
        else:
            names = f"{', '.join(absent[:-1])}, and {absent[-1]}"
        raise TypeError(
            f"{function}() missing {len(absent)} required positional "
            f"argument{_plural(len(absent))}: {names}"
        )
    return [None if value is missing else value for value in values]
