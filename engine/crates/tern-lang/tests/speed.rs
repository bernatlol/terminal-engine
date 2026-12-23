//! Speed target of the VM: the recursive `fib(30)` takes less than 3 s.
//!
//! Only meaningful in release, so it is ignored by default: run it with `scripts\bench.ps1`.

use std::time::Instant;

use tern_lang::{SharedBuffer, Vm};

const FIB: &str = "\
def fib(n):
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(30))
";

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn fib_30_takes_less_than_3_s() {
    let module = tern_lang::parse(FIB, "fib.tern").expect("a valid program");
    let program = tern_lang::compile(&module).expect("it compiles");
    // Median of five: other programs running do not move it much.
    let mut seconds: Vec<f64> = (0..5)
        .map(|_| {
            let output = SharedBuffer::default();
            let mut vm = Vm::new(Box::new(output.clone()));
            let start = Instant::now();
            vm.run(&program, "fib.tern", FIB).expect("it runs");
            let elapsed = start.elapsed().as_secs_f64();
            assert_eq!(output.text(), "832040\n");
            elapsed
        })
        .collect();
    seconds.sort_by(f64::total_cmp);
    let median = seconds[seconds.len() / 2];
    println!("fib(30)  {median:6.2} s");
    assert!(
        median < 3.0,
        "fib(30) took {median:.2} s, the target is 3 s"
    );
}
