//! Speed targets of the Tern machine: the recursive `fib(30)` takes less than 1.5 s.
//! The other loops measure what the inline caches are for: attributes, methods and operator methods.
//!
//! Only meaningful in release, so they are ignored by default: run them with `scripts\bench.ps1`.

use std::time::Instant;

use tern_lang::{SharedBuffer, Vm};

const FIB: &str = "\
def fib(n):
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(30))
";

const METHODS: &str = "\
class Vector:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def length_squared(self):
        return self.x * self.x + self.y * self.y

vector = Vector(1, 2)
total = 0
for i in range(3000000):
    total += vector.length_squared()
print(total)
";

const ATTRIBUTES: &str = "\
class Base:
    speed = 3

class Middle(Base):
    pass

class Player(Middle):
    def __init__(self):
        self.a = self.b = self.c = self.d = 0
        self.e = self.f = self.g = 0
        self.step = 1
        self.x = 0

player = Player()
for i in range(3000000):
    player.x = player.x + player.step + player.speed
print(player.x)
";

const OPERATORS: &str = "\
class Vector:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def __add__(self, other):
        return Vector(self.x + other.x, self.y + other.y)

position = Vector(0, 0)
step = Vector(1, 2)
for i in range(1000000):
    position = position + step
print(position.x, position.y)
";

/// Runs a program five times and fails when the median time passes the limit, so that other
/// programs running do not move it much.
fn measure(name: &str, source: &str, expected: &str, limit: f64) {
    let file = format!("{name}.tern");
    let module = tern_lang::parse(source, &file).expect("a valid program");
    let program = tern_lang::compile(&module).expect("it compiles");
    let mut seconds: Vec<f64> = (0..5)
        .map(|_| {
            let output = SharedBuffer::default();
            let mut vm = Vm::new(Box::new(output.clone()));
            let start = Instant::now();
            vm.run(&program, &file, source).expect("it runs");
            let elapsed = start.elapsed().as_secs_f64();
            assert_eq!(output.text(), expected);
            elapsed
        })
        .collect();
    seconds.sort_by(f64::total_cmp);
    let median = seconds[seconds.len() / 2];
    println!("{name:12}{median:6.2} s");
    assert!(
        median < limit,
        "{name} took {median:.2} s, the limit is {limit} s"
    );
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn fib_30_takes_less_than_1_5_s() {
    measure("fib(30)", FIB, "832040\n", 1.5);
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn method_calls() {
    measure("methods", METHODS, "15000000\n", 3.0);
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn attribute_access() {
    measure("attributes", ATTRIBUTES, "12000000\n", 3.0);
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn operator_methods() {
    measure("operators", OPERATORS, "1000000 2000000\n", 3.0);
}
