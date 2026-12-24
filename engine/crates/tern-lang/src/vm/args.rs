//! Helpers for the native functions: counting and converting arguments, and wording the errors the way
//! CPython does.

use super::Vm;
use super::error::{VmResult, type_error};
use super::pystr::Text;
use super::value::{Args, Value};

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The error of a function that takes `min` to `max` positional arguments, in the words of functions
/// that parse them without a fixed signature: `max expected at least 1 argument, got 0`.
pub(super) fn expected(name: &str, given: usize, min: usize, max: usize) -> VmResult<()> {
    if (min..=max).contains(&given) {
        return Ok(());
    }
    let (bound, n) = if min == max {
        ("", min)
    } else if given < min {
        ("at least ", min)
    } else {
        ("at most ", max)
    };
    Err(type_error(format!(
        "{name} expected {bound}{n} argument{}, got {given}",
        plural(n)
    )))
}

/// The error of a function that takes `min` to `max` positional arguments, in the words of functions
/// with a fixed signature: `len() takes exactly one argument (0 given)`.
pub(super) fn takes(name: &str, given: usize, min: usize, max: usize) -> VmResult<()> {
    if (min..=max).contains(&given) {
        return Ok(());
    }
    let what = if max == 0 {
        "no arguments".to_string()
    } else if min == max {
        if min == 1 {
            "exactly one argument".to_string()
        } else {
            format!("exactly {min} arguments")
        }
    } else if given < min {
        format!("at least {min} argument{}", plural(min))
    } else {
        format!("at most {max} argument{}", plural(max))
    };
    Err(type_error(format!("{name}() takes {what} ({given} given)")))
}

impl Args {
    /// The arguments of a function with these parameters, matched as Python matches those of a
    /// function it defines: `positional` can be given by position or by name, and the first
    /// `required` of them must be; `keyword_only` only by name. Each place of the answer is that of
    /// a parameter, in order, with `Undefined` for one that was not given. `function` is the name
    /// the messages use. The positional arguments start at `skip`: 1 for a method, which gets the
    /// object first.
    pub fn bind(
        &self,
        function: &str,
        skip: usize,
        positional: &[&str],
        required: usize,
        keyword_only: &[&str],
    ) -> VmResult<Vec<Value>> {
        let fail = |message: String| Err(type_error(format!("{function}() {message}")));
        let given = self.positional.get(skip..).unwrap_or_default();
        let mut values = vec![Value::Undefined; positional.len() + keyword_only.len()];
        let taken = given.len().min(positional.len());
        values[..taken].copy_from_slice(&given[..taken]);
        for (name, value) in &self.keywords {
            let at = positional
                .iter()
                .chain(keyword_only)
                .position(|&p| p == &**name);
            match at {
                Some(at) if values[at].is_undefined() => values[at] = *value,
                Some(_) => return fail(format!("got multiple values for argument '{name}'")),
                None => return fail(format!("got an unexpected keyword argument '{name}'")),
            }
        }
        if given.len() > positional.len() {
            let most = positional.len();
            let takes = if required == most {
                format!("{most} positional argument{}", plural(most))
            } else {
                format!("from {required} to {most} positional arguments")
            };
            let were = if given.len() == 1 { "was" } else { "were" };
            return fail(format!("takes {takes} but {} {were} given", given.len()));
        }
        let missing: Vec<String> = (0..required)
            .filter(|&at| values[at].is_undefined())
            .map(|at| format!("'{}'", positional[at]))
            .collect();
        if !missing.is_empty() {
            let names = match &missing[..] {
                [a] => a.clone(),
                [a, b] => format!("{a} and {b}"),
                [first @ .., last] => format!("{}, and {last}", first.join(", ")),
                [] => unreachable!("checked above"),
            };
            return fail(format!(
                "missing {} required positional argument{}: {names}",
                missing.len(),
                plural(missing.len())
            ));
        }
        Ok(values)
    }

    /// Removes and returns the keyword argument with this name.
    pub fn keyword(&mut self, name: &str) -> Option<Value> {
        let at = self.keywords.iter().position(|(k, _)| &**k == name)?;
        Some(self.keywords.remove(at).1)
    }

    /// Fails if keyword arguments are left over after the known ones were taken.
    pub(super) fn no_more_keywords(&self, function: &str) -> VmResult<()> {
        match self.keywords.first() {
            Some((name, _)) => Err(type_error(format!(
                "{function}() got an unexpected keyword argument '{name}'"
            ))),
            None => Ok(()),
        }
    }

    /// For the functions whose parameters can be passed by name: puts the keyword arguments in the
    /// places of `parameters`, the first `required` of which must be given.
    pub(super) fn by_name(
        &mut self,
        function: &str,
        parameters: &[&str],
        required: usize,
    ) -> VmResult<()> {
        let missing = |at: usize| {
            type_error(format!(
                "{function}() missing required argument '{}' (pos {})",
                parameters[at],
                at + 1
            ))
        };
        for (at, parameter) in parameters.iter().enumerate() {
            let Some(value) = self.keyword(parameter) else {
                continue;
            };
            let given = self.positional.len();
            if at < given {
                return Err(type_error(format!(
                    "argument for {function}() given by name ('{parameter}') and position ({})",
                    at + 1
                )));
            }
            if at > given && given < required {
                return Err(missing(given));
            }
            // The optional parameters in between stay at their default.
            self.positional.resize(at, Value::None);
            self.positional.push(value);
        }
        self.no_more_keywords(function)?;
        let given = self.positional.len();
        if given < required {
            return Err(missing(given));
        }
        if given > parameters.len() {
            return Err(type_error(format!(
                "{function}() takes at most {} arguments ({given} given)",
                parameters.len()
            )));
        }
        Ok(())
    }

    pub(super) fn no_keywords(&self, function: &str) -> VmResult<()> {
        if self.keywords.is_empty() {
            Ok(())
        } else {
            Err(type_error(format!(
                "{function}() takes no keyword arguments"
            )))
        }
    }

    pub(super) fn get(&self, index: usize) -> Value {
        self.positional.get(index).copied().unwrap_or_default()
    }
}

impl Vm {
    /// `set.union` or `frozenset.union`: the name of a method as the errors about its call give it,
    /// by the type of its receiver.
    pub(super) fn method_name(&self, args: &Args, method: &str) -> String {
        format!("{}.{method}", self.type_name(args.get(0)))
    }

    /// The type of a value as the errors about an argument name it: `None` rather than `NoneType`.
    pub(super) fn argument_type(&self, value: Value) -> std::borrow::Cow<'static, str> {
        match value {
            Value::None => "None".into(),
            _ => self.type_name(value),
        }
    }

    /// The text of a value that is a string.
    pub(super) fn text(&self, value: Value) -> Option<Text> {
        self.heap.as_str(value)
    }

    /// An integer argument (`__index__`): integers and booleans.
    pub(super) fn index_arg(&self, value: Value) -> VmResult<i64> {
        match value {
            Value::Int(i) => Ok(i),
            Value::Bool(b) => Ok(i64::from(b)),
            _ if let Some(i) = self.int_value(value) => Ok(i),
            _ => Err(type_error(format!(
                "'{}' object cannot be interpreted as an integer",
                self.type_name(value)
            ))),
        }
    }

    /// An integer argument that is `None` when omitted.
    pub(super) fn optional_index(&self, value: Value) -> VmResult<Option<i64>> {
        match value {
            Value::None | Value::Undefined => Ok(None),
            _ => self.index_arg(value).map(Some),
        }
    }

    /// A number argument as a float.
    pub(super) fn float_arg(&self, value: Value) -> VmResult<f64> {
        match value {
            Value::Float(f) => Ok(f),
            Value::Int(i) => Ok(i as f64),
            Value::Bool(b) => Ok(f64::from(u8::from(b))),
            _ if let Some(i) = self.int_value(value) => Ok(i as f64),
            _ => Err(type_error(format!(
                "must be real number, not {}",
                self.type_name(value)
            ))),
        }
    }

    /// What a method that the class of an object has under this name gives for it: how `math`
    /// and `float()` ask `__float__`, `__index__` and the like.
    pub(super) fn ask_number(&mut self, value: Value, name: &str) -> VmResult<Option<Value>> {
        let Some(class) = self.instance_class(value) else {
            return Ok(None);
        };
        let Some(method) = self
            .symbols
            .lookup(name)
            .and_then(|symbol| self.class_lookup(class, symbol))
        else {
            return Ok(None);
        };
        self.call_special(value, method, &[]).map(Some)
    }

    /// [`Vm::float_arg`] that also takes an object with `__float__` or `__index__`.
    pub(super) fn real_arg(&mut self, value: Value) -> VmResult<f64> {
        let kind = self.type_name(value);
        if let Some(number) = self.ask_number(value, "__float__")? {
            return match number {
                Value::Float(f) => Ok(f),
                other => Err(type_error(format!(
                    "{kind}.__float__ returned non-float (type {})",
                    self.type_name(other)
                ))),
            };
        }
        let value = self.integral_arg(value)?;
        self.float_arg(value)
    }

    /// The `int` that `__index__` of an object gives; other values as they are.
    pub(super) fn integral_arg(&mut self, value: Value) -> VmResult<Value> {
        match self.ask_number(value, "__index__")? {
            None => Ok(value),
            Some(number @ (Value::Int(_) | Value::Bool(_))) => Ok(number),
            Some(other) => Err(type_error(format!(
                "__index__ returned non-int (type {})",
                self.type_name(other)
            ))),
        }
    }

    /// The text of the receiver of a string method.
    pub(super) fn this_str(&self, args: &Args) -> VmResult<Text> {
        match self.text(args.get(0)) {
            Some(text) => Ok(text),
            None => Err(type_error(format!(
                "descriptor requires a 'str' object but received a '{}'",
                self.type_name(args.get(0))
            ))),
        }
    }
}
